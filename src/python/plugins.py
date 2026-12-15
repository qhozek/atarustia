"""Compatibility surface for trusted, account-local Ataraxia source modules."""
import asyncio
import contextlib
import contextvars
import hashlib
import html
import io
import tokenize
import importlib.metadata
import shutil
import inspect
import json
import os
import re
import shlex
import sys
import types

import bridge_telegram as telegram
import bridge_inline as ui
import bridge_loops as loops

_instances = {}


def context_for(owner, token):
    item = _instances.get((owner, token))
    if item is not None:
        instance = item[0]
        return instance.client, instance.db


def package(name, **members):
    mod = types.ModuleType(name)
    mod.__dict__.update(members)
    sys.modules[name] = mod
    return mod


def get_args_raw(message):
    text = getattr(message, "message", message)
    parts = text.split(maxsplit=1) if isinstance(text, str) else []
    return parts[1] if len(parts) == 2 else ""


def get_args(message):
    text = get_args_raw(message)
    try:
        return shlex.split(text)
    except ValueError:
        return text.split()


def get_args_split_by(message, separator):
    parts = [get_args_raw(message)]
    for sep in ([separator] if isinstance(separator, str) else separator):
        parts = [piece for part in parts for piece in part.split(sep)]
    return [s.strip() for s in parts if s.strip()]


def get_args_html(message):
    text = message.raw_text or ""
    parts = text.split(maxsplit=1)
    if len(parts) != 2:
        return ""
    from copy import copy
    start = len(text[:-len(parts[1])].encode("utf-16-le")) // 2
    entities = []
    for original in message.entities or []:
        end = original.offset + original.length
        if end > start:
            entity = copy(original)
            entity.offset = max(0, original.offset - start)
            entity.length = end - start - entity.offset
            entities.append(entity)
    return telegram.tl.extensions.html.unparse(parts[1], entities)


def get_topic(message):
    reply = getattr(message, "reply_to", None)
    if getattr(reply, "forum_topic", False):
        return reply.reply_to_top_id or reply.reply_to_msg_id
    return None


async def answer_file(message, file, caption=None, **options):
    if topic := get_topic(message):
        options.setdefault("reply_to", topic)
    try:
        sent = await message.client.send_file(message.peer_id, file, caption=caption, **options)
    except Exception:
        if caption:
            return await answer(message, caption)
        raise
    if message.out:
        with contextlib.suppress(telegram.tl.errors.RPCError):
            await message.delete()
    return sent


async def answer(message, response="", *, markdown=None, reply_markup=None, **options):
    if isinstance(message, list):
        message = message[0]
    if isinstance(message, ui.InlineMessage):
        return await message.edit(response, reply_markup, markdown=markdown, **options)
    if reply_markup:
        return await ui.current.get().form(response, message, reply_markup, markdown=markdown, **options)
    edit = message.out and not message.via_bot_id and not message.fwd_from
    if edit:
        options.pop("reply_to", None)
    else:
        options.setdefault("reply_to", message.reply_to_msg_id or get_topic(message))
    send = message.edit if edit else message.respond
    rich = options.pop("rich", None)
    if markdown is not None or rich is not None:
        options.pop("parse_mode", None)
        return await send(response, rich=markdown if markdown is not None else rich, **options)

    asfile = options.pop("asfile", False)
    if isinstance(response, str) and not asfile:
        mode = options.pop("parse_mode", message.client.parse_mode)
        parser = telegram.utils.sanitize_parse_mode(mode)
        text, entities = parser.parse(response) if parser else (response, [])
        if len(text.encode("utf-16-le")) // 2 < 4096:
            options.setdefault("link_preview", False)
            options.setdefault("formatting_entities", entities)
            return await send(text, parse_mode=None, **options)
        response = text
        options.setdefault("filename", "command_result.txt")
        options.setdefault("caption", message.client._bridge.too_long)
    if isinstance(response, telegram.types.Message):
        if edit and not message.media:
            return await message.edit(response.message, file=response.media, parse_mode=None,
                                      formatting_entities=response.entities or [])
        return await message.respond(response, **options)
    if isinstance(response, str):
        response = response.encode()
    if isinstance(response, bytes):
        response = io.BytesIO(response)
    if filename := options.pop("filename", None):
        response.name = filename
    options.setdefault("reply_to", message.reply_to_msg_id or get_topic(message))
    return await answer_file(message, response, **options)


def mark(kind):
    def decorator(*tags, **flags):
        def wrap(fn):
            setattr(fn, kind, True)
            fn.filters = {**dict.fromkeys(tags, True), **flags}
            return fn
        if len(tags) == 1 and callable(tags[0]):
            fn, tags = tags[0], ()
            return wrap(fn)
        return wrap
    return decorator


class ConfigValue:
    def __init__(self, option, default=None, doc="", *, validator=None, on_change=None, folder=None, **kwargs):
        self.folder = folder
        self.option = option
        self.default = default
        self.doc = doc
        self.validator = validator
        self.on_change = on_change
        if kwargs:
            raise NotImplementedError(f"unsupported config options: {list(kwargs)}")


class ValidationError(ValueError):
    pass


class Validator(dict):
    """JSON schema shared with Rust and callable API used by Python modules."""
    @property
    def internal_id(self):
        return {"telegram_id": "TelegramID", "entity_like": "RegExp", "none": "NoneType",
                "fixed_integer": "Integer"}.get(self["type"], self["type"].title().replace("_", ""))

    @property
    def doc(self):
        return json.loads(_current.get().client._bridge.validator_docs(json.dumps(self)))

    def validate(self, value):
        return self._validate(value, _current.get().client._bridge)

    def _validate(self, value, bridge):
        try:
            checked = json.loads(bridge.validate_config(json.dumps(self), json.dumps(value)))
        except ValueError as exc:
            raise ValidationError(str(exc)) from exc
        return RandomLinkList(checked) if self.get("random_link") else checked


class RandomLinkList(list):
    def __str__(self):
        import random
        return random.choice(self) if self else ""

    def __bytes__(self):
        return str(self).encode()


class ModuleConfig(dict):
    def __init__(self, *values):
        if values and isinstance(values[0], str):
            if len(values) % 3:
                raise ValueError("expected option, default, doc")
            values = [ConfigValue(*values[i:i+3]) for i in range(0, len(values), 3)]
        self._pending = []
        self._config = {item.option: item for item in values}
        super().__init__((k, item.default) for k, item in self._config.items())

    def _checked(self, key, value):
        validator = self._config[key].validator
        if validator and value is not None and hasattr(self, "_bridge"):
            return validator._validate(value, self._bridge)
        return value

    def __setitem__(self, key, value):
        value = self._checked(key, value)
        if hasattr(self, "_bridge"):
            saved = dict(self)
            saved[key] = value
            self._bridge.write(self._name, "__config__", json.dumps(saved, allow_nan=False))
        self._changed(key, value)

    def _changed(self, key, value, notify=True):
        changed = self.get(key) != value
        super().__setitem__(key, value)
        callback = self._config[key].on_change
        if notify and changed and callback:
            if inspect.iscoroutinefunction(callback):
                self._pending.append(callback)
            else:
                callback()

    async def flush(self):
        while self._pending:
            await self._pending.pop(0)()

    def metadata(self):
        return dict(config={k: self.getdef(k) for k in self},
                    config_docs={k: self.getdoc(k) for k in self},
                    config_folders={k: v.folder for k, v in self._config.items() if v.folder},
                    validators={k: v.validator for k, v in self._config.items() if v.validator})

    def getdef(self, key):
        return self._config[key].default

    def getdoc(self, key):
        doc = self._config[key].doc
        return str(doc() if callable(doc) else doc)


class Strings(dict):
    def __call__(self, key, *args):
        return self[key]


class LoadError(Exception):
    pass


class SelfUnload(Exception):
    pass


class SelfSuspend(Exception):
    pass


_current = contextvars.ContextVar("module_registry")
_can_invoke = contextvars.ContextVar("can_invoke", default=False)
_invocations = contextvars.ContextVar("module_calls", default=())


class Registry:
    """A snapshot of the account's committed module revisions for one invocation."""
    def __init__(self, executor):
        self.client, self.db = executor.client, executor.db
        self.commands, self.watchers, self.libraries = {}, [], []
        self._by_name = {}
        aliases = self.db.get("Settings", "aliases", {})
        self.aliases = {k.casefold(): v for k, v in aliases.items()
                        if isinstance(k, str) and isinstance(v, str)} if isinstance(aliases, dict) else {}
        self.modules = []
        bridge = self.client._bridge
        for token in bridge.active_plugins:
            record = _instances.get((executor.tg_id, token))
            if record is None:
                continue
            instance, commands, watchers = record
            if instance._loops:
                instance._loop_registry = self
            self.modules.append(instance)
            self._by_name[instance.name.casefold()] = instance
            self._by_name[type(instance).__name__.casefold()] = instance
            self.commands.update(commands)
            self.watchers.extend(watchers)
            for lib in instance._libraries.values():
                if lib not in self.libraries:
                    self.libraries.append(lib)
                    self._by_name[lib.name.casefold()] = lib
        for key, module in executor._modules.items():
            if key not in self._by_name:
                self._by_name[key] = module
                self.modules.append(module)
        for obj in [*self.modules, *self.libraries]:
            if isinstance(obj, Module):
                obj.client._bridge = obj.db._bridge = bridge
                if hasattr(obj, "config"):
                    obj.config._bridge = bridge

    def lookup(self, name):
        return self._by_name.get(name.casefold(), False)

    def get_prefix(self):
        return self.client._bridge.prefix

    def dispatch(self, command):
        parts = command.strip().split(maxsplit=1)
        if not parts:
            return command, None
        name, args = parts[0].casefold(), parts[1:]
        seen = set()
        while name in self.aliases and name not in self.commands:
            if name in seen or len(seen) >= 16:
                raise ValueError("alias cycle")
            seen.add(name)
            target = self.aliases[name].split(maxsplit=1)
            if not target:
                return command, None
            name, args = target[0].casefold(), target[1:] + args
        return " ".join([name, *args]), self.commands.get(name)


class LoopRegistry:
    """Follow current registrations without pinning a previous plugin revision."""
    def __init__(self, instance):
        self.instance = instance

    def __getattr__(self, name):
        return getattr(self.instance._loop_registry, name)


class Module:
    strings = {}

    @property
    def allmodules(self):
        return _current.get()

    def lookup(self, name):
        return self.allmodules.lookup(name)

    @property
    def commands(self):
        return self._commands

    ataraxia_commands = commands

    def get(self, key, default=None):
        return self._db.get(self.__class__.__name__, key, default)

    def set(self, key, value):
        return self._db.set(self.__class__.__name__, key, value)

    async def invoke(self, command, args=None, peer=None, message=None, edit=False):
        current = getattr(self, "_command_message", None)
        if not _can_invoke.get():
            raise PermissionError("invoking another command requires the account owner")
        if command in ("config", "cfg") and message is current and message:
            self._config_target = args or self.name
            return message
        if message is None and peer is None:
            raise ValueError("Either peer or message must be specified")
        resolved, fn = self.allmodules.dispatch(command)
        if fn is None:
            raise ValueError(f"Python command {command} not found")
        stack = _invocations.get()
        if fn in stack or len(stack) >= 16:
            raise ValueError("recursive command invocation")
        token = _invocations.set((*stack, fn))
        try:
            text = f"{self.get_prefix()}{resolved} {args or ''}".strip()
            if peer is not None:
                sent = await self.client.send_message(peer, text)
            else:
                sent = await (message.edit if edit else message.respond)(text)
            self.client._bridge.mark_invoked(sent.chat_id, sent.id)
            if await matches(sent, getattr(fn, "filters", {}), self.get_prefix()):
                await fn(sent)
                if hasattr(fn.__self__, "config"):
                    await fn.__self__.config.flush()
            return sent
        finally:
            _invocations.reset(token)

    def get_prefix(self):
        return self.client._bridge.prefix

    async def import_lib(self, url, *, suspend_on_error=False):
        try:
            if not url.startswith("https://"):
                raise ValueError("library requires an HTTPS URL")
            if url in self._libraries:
                return self._libraries[url]
            bridge = self.client._bridge
            for lib in self.allmodules.libraries:
                if lib.source_url == url:
                    if hasattr(lib, "config"):
                        load_options(lib)
                        await lib.config.flush()
                    return self._attach_library(url, lib)
            source = await asyncio.to_thread(bridge.library_source, url)
            if missing := preflight(source):
                raise ImportError("missing library dependencies: " + ", ".join(missing))
            name = "ataraxia.libraries._" + hashlib.sha256(url.encode()).hexdigest()
            mod = types.ModuleType(name)
            mod.__package__ = "ataraxia.libraries"
            mod.__file__ = name + ".py"
            previous = sys.modules.get(name)
            sys.modules[name] = mod
            try:
                exec(compile(source, mod.__file__, "exec", dont_inherit=True), vars(mod))
                classes = [c for c in vars(mod).values() if inspect.isclass(c)
                           and c.__module__ == name and issubclass(c, Library)]
                if len(classes) != 1 or not classes[0].__name__.endswith("Lib"):
                    raise ImportError("expected one loader.Library class ending in Lib")
                lib = classes[0]()
                lib.name, lib.source_url = type(lib).__name__, url
                lib._libraries, lib._commands = {}, {}
                lib._pending_updates = None
                old = self.lookup(lib.name)
                if old and not isinstance(old, Library):
                    raise ImportError("library name conflicts with a module")
                if old and not newer_library(lib, old):
                    lib = old
                else:
                    bind(lib, self, load_config=False)
                    if hasattr(lib, "init") and not callable(lib.init):
                        raise TypeError("library init must be callable")
                    await hook(lib, "init")
                    if hasattr(lib, "config") and not isinstance(lib.config, ModuleConfig):
                        raise TypeError("expected loader.LibraryConfig")
                    load_options(lib)
                    if old and callable(getattr(old, "on_lib_update", None)):
                        await old.on_lib_update(lib)
                if bridge.installing:
                    await asyncio.to_thread(bridge.save_library, url, source)
            finally:
                if previous is None:
                    sys.modules.pop(name, None)
                else:
                    sys.modules[name] = previous
            if old and lib is not old:
                self.allmodules.libraries.remove(old)
                self._replace_library(old, lib)
                if self._pending_updates is not None:
                    self._pending_updates.append((old, lib))
                else:
                    self._update_consumers(old, lib)
            return self._attach_library(url, lib)
        except Exception as exc:
            if suspend_on_error:
                raise SelfSuspend("Required library is not available or is corrupted.") from exc
            raise

    def _attach_library(self, url, lib):
        lib._publish(self)
        self._libraries[url] = lib
        if lib not in self.allmodules.libraries:
            self.allmodules.libraries.append(lib)
            self.allmodules._by_name[lib.name.casefold()] = lib
        return lib

    def _update_consumers(self, old, new):
        for owner in self.allmodules.modules:
            if isinstance(owner, Module) and owner is not self:
                owner._replace_library(old, new)

    def _replace_library(self, old, new):
        for url, saved in self._libraries.items():
            if saved is old:
                new._publish(self)
                self._libraries[url] = new
        for key, value in list(vars(self).items()):
            if value is old:
                setattr(self, key, new)

    async def _sync_libraries(self, refresh=True):
        for lib in list(self._libraries.values()):
            if hasattr(lib, "config"):
                if refresh:
                    load_options(lib)
                await lib.config.flush()


def newer_library(new, old):
    version, previous = getattr(new, "version", None), getattr(old, "version", None)
    return isinstance(version, tuple) and (not isinstance(previous, tuple) or version > previous)


class Library(Module):
    def _publish(self, owner):
        if getattr(owner, "_catalog", None) is not None:
            config = getattr(self, "config", None) or ModuleConfig()
            owner._catalog.register(json.dumps(dict(
                name=self.name, description="", **config.metadata()), allow_nan=False))

    _lib_get = Module.get
    _lib_set = Module.set


def identity(value):
    return value


def permission(bits):
    def decorate(fn):
        fn.security = getattr(fn, "security", 0) | 1 | bits
        return fn
    return decorate


def configure():
    validators = package("ataraxia.validators", Validator=Validator, ValidationError=ValidationError,
        Boolean=lambda: Validator(type="boolean"),
        Integer=lambda minimum=None, maximum=None, digits=None: (
            Validator(type="integer", min=minimum, max=maximum) if digits is None else
            Validator(type="fixed_integer", min=minimum, max=maximum, digits=digits)),
        EntityLike=lambda: Validator(type="entity_like"),
        Emoji=lambda length=None, min_len=None, max_len=None: Validator(
            type="emoji", min_len=length if length is not None else min_len,
            max_len=length if length is not None else max_len),
        RegExp=lambda regex, flags=None, description=None: Validator(
            type="reg_exp", regex=regex, flags=int(flags or 0), description=description),
        RandomLink=lambda: Validator(type="series", item=Validator(type="link"), min_len=1, random_link=True),
        Float=lambda minimum=None, maximum=None: Validator(type="float", min=minimum, max=maximum),
        String=lambda length=None, min_len=None, max_len=None: Validator(
            type="string", min_len=length if length is not None else min_len,
            max_len=length if length is not None else max_len),
        Choice=lambda possible_values: Validator(type="choice", values=possible_values),
        MultiChoice=lambda possible_values: Validator(type="multi_choice", values=possible_values),
        Series=lambda validator=None, min_len=None, max_len=None, fixed_len=None: Validator(
            type="series", item=validator or Validator(type="string"),
            min_len=fixed_len if fixed_len is not None else min_len,
            max_len=fixed_len if fixed_len is not None else max_len),
        Union=lambda *validators: Validator(type="union", items=validators),
        NoneType=lambda: Validator(type="none"),
        Link=lambda: Validator(type="link"), TelegramID=lambda: Validator(type="telegram_id"),
        Hidden=lambda validator=None: Validator(type="hidden", inner=validator or Validator(type="string")))
    loader = package("ataraxia.loader", Module=Module, ConfigValue=ConfigValue,
                     ModuleConfig=ModuleConfig, validators=validators, tds=identity,
                     owner=permission(1), sudo=identity, support=identity,
                     pm=permission(1 << 12), unrestricted=permission(0x1ff9),
                     loop=loops.loop, InfiniteLoop=loops.InfiniteLoop, StopLoop=loops.StopLoop,
                     command=mark("is_command"), inline_handler=mark("is_inline_handler"), watcher=mark("is_watcher"),
                     LoadError=LoadError, SelfUnload=SelfUnload, SelfSuspend=SelfSuspend,
                     Library=Library, LibraryConfig=ModuleConfig)
    roles = ("group_owner", "group_admin_add_admins", "group_admin_change_info",
             "group_admin_ban_users", "group_admin_delete_messages", "group_admin_pin_messages",
             "group_admin_invite_users", "group_admin", "group_member")
    for bit, role in enumerate(roles, 3):
        setattr(loader, role, permission(1 << bit))
    utils = package("ataraxia.utils", answer=answer, answer_file=answer_file, get_topic=get_topic,
                    get_args_raw=get_args_raw, get_args_split_by=get_args_split_by,
                    get_args_html=get_args_html,
                    get_args=get_args, escape_html=lambda text: html.escape(str(text), quote=False),
                    get_chat_id=lambda message: telegram.utils.resolve_id(message.chat_id)[0],
                    get_entity_id=lambda entity: telegram.utils.get_peer_id(entity, add_mark=False))
    inline_types = package("ataraxia.inline.types", InlineCall=ui.InlineCall, InlineMessage=ui.InlineMessage, InlineQuery=ui.InlineQuery)
    inline = package("ataraxia.inline", __path__=[], types=inline_types, InlineManager=ui.InlineManager,
                     InlineCall=ui.InlineCall, InlineMessage=ui.InlineMessage, InlineQuery=ui.InlineQuery)
    inline.botapi = sys.modules["ataraxia.inline.botapi"] = ui.botapi
    inline.botapi.InlineQuery = ui.InlineQuery
    inline.botapi.CallbackQuery = ui.InlineCall
    inline.screens = sys.modules["ataraxia.inline.screens"] = ui.screens
    api_types = package("ataraxia.types", StopLoop=loops.StopLoop, Module=Module, Library=Library, LibraryConfig=ModuleConfig)
    modules = package("ataraxia.modules", __path__=[])
    libraries = package("ataraxia.libraries", __path__=[])
    package("ataraxia", __path__=[], modules=modules, types=api_types, inline=inline, libraries=libraries, loader=loader, utils=utils,
            validators=validators)


def bind(instance, executor, *, load_config=True):
    instance.client = instance._client = executor.client
    if not hasattr(instance, "inline"):
        instance.inline = ui.InlineManager(instance)
    instance.db = instance._db = executor.db
    instance.tg_id = instance._tg_id = executor.tg_id
    lang = executor.client._bridge.language.split()[0]
    cls = type(instance)
    instance.strings = Strings(cls.strings)
    instance.strings.update(getattr(cls, "strings_" + lang, {}))
    if load_config:
        load_options(instance)


def load_options(instance):
    cls = type(instance)
    if hasattr(instance, "config"):
        saved = instance.db.get(cls.__name__, "__config__", None)
        if saved is None:
            saved = instance.db.get(instance.name, "__config__", {})
        config = instance.config
        initialized = hasattr(config, "_bridge")
        config._bridge = instance.client._bridge
        config._name = cls.__name__
        for key in config:
            default = config.getdef(key)
            if isinstance(instance, Library) and key not in saved:
                default = os.environ.get(f"{cls.__name__}.{key}") or default
            try:
                value = config._checked(key, saved.get(key, default))
            except ValueError:
                if not isinstance(instance, Library):
                    raise
                value = config.getdef(key)
            config._changed(key, value, notify=initialized)


async def hook(instance, name):
    fn = getattr(instance, name, None)
    if fn:
        args = (instance.client, instance.db) if len(inspect.signature(fn).parameters) == 2 else ()
        result = fn(*args)
        if inspect.isawaitable(result):
            await result


async def matches(message, flags, prefix):
    if not flags:
        return True
    text = message.raw_text or ""
    mime = getattr(message.file, "mime_type", "") or ""
    checks = {"out": message.out, "in": not message.out, "only_messages": True,
              "only_text": bool(text), "mention": message.mentioned}
    for key, present in {
        "pm": message.is_private, "groups": message.is_group, "channels": message.is_channel,
        "media": message.media, "commands": text.startswith(prefix), "docs": message.document,
        "forwards": message.fwd_from, "reply": message.reply_to_msg_id,
        "inline": message.via_bot_id, "stickers": message.sticker,
        "photos": mime.startswith("image/"), "videos": mime.startswith("video/"),
        "audios": mime.startswith("audio/"), "mention": message.mentioned,
    }.items():
        checks["only_" + key] = bool(present)
        checks["no_" + key] = not present
    checks["only_channels"] &= not message.is_group
    for key, value in flags.items():
        if key in checks:
            ok = bool(checks[key]) == bool(value)
        elif key in ("startswith", "endswith"):
            ok = getattr(text, key)(value)
        elif key == "contains":
            ok = value in text
        elif key == "regex":
            ok = re.search(value, text)
        elif key == "filter":
            ok = value(message)
            if inspect.isawaitable(ok):
                ok = await ok
        elif key in ("from_id", "chat_id"):
            target = message.sender_id if key == "from_id" else message.chat_id
            ok = target == value
        elif key in ("alias", "aliases") or key.endswith("_doc"):
            continue
        else:
            raise NotImplementedError(f"handler filter {key}")
        if not ok:
            return False
    return True


def preflight(source, inline_ready=True):
    """Only real, standalone comments can request packages. Never execute source here."""
    missing = []
    for token in tokenize.generate_tokens(io.StringIO(source).readline):
        if token.type != tokenize.COMMENT or token.line[:token.start[1]].strip():
            continue
        tag, _, value = token.string[1:].strip().partition(":")
        value = value.strip()
        if tag == "scope" and value == "ffmpeg" and not shutil.which("ffmpeg"):
            raise LoadError("ffmpeg_required")
        if tag == "scope" and value == "inline" and not inline_ready:
            raise LoadError("module requires a connected inline bot")
        if tag == "packages" and value:
            raise LoadError(f"system dependencies require manual review: {value}")
        if tag != "requires" or not value:
            continue
        from packaging.requirements import Requirement
        for item in value.split():
            requirement = Requirement(item)
            if requirement.url or requirement.marker or len(item) > 256:
                raise LoadError("expected a package name with optional version constraints")
            if requirement.name.lower() == "aiogram":
                raise LoadError("aiogram is not supported, use self.inline")
            try:
                installed = importlib.metadata.version(requirement.name)
            except importlib.metadata.PackageNotFoundError:
                missing.append(str(requirement))
                continue
            if installed not in requirement.specifier:
                raise LoadError(f"dependency conflict: {item}, installed {installed}")
    return sorted(set(missing))


def dependency_plan(source):
    compile(source, "<module>", "exec", dont_inherit=True)
    missing = preflight(source)
    if len(missing) > 64:
        raise LoadError("too many module dependencies")
    pins = []
    if missing:
        from packaging.requirements import Requirement
        for package in importlib.metadata.distributions():
            pins.append(str(Requirement(f"{package.name}=={package.version}")))
    return json.dumps(dict(executable=sys.executable, missing=missing, pins=sorted(set(pins))))


async def prepare(key, source, executor, origin="<file>"):
    importlib.invalidate_caches()
    if missing := preflight(source, getattr(executor.client._bridge, "inline_ready", False)):
        raise LoadError("missing dependency in ATARUSTIA_PYTHON: " + ", ".join(missing))
    name = f"ataraxia.modules._external_{key[0]}_{key[1]}"
    mod = package(name, __package__="ataraxia.modules", __file__=name + ".py")
    try:
        exec(compile(source, mod.__file__, "exec", dont_inherit=True), vars(mod))
        classes = [c for c in vars(mod).values() if inspect.isclass(c)
                   and c.__module__ == name and issubclass(c, Module) and not issubclass(c, Library)]
        if len(classes) != 1:
            raise LoadError("expected one loader.Module class")
        cls, = classes
        instance = cls()
        instance._commands, instance._libraries = {}, {}
        instance._pending_updates = []
        instance.inline_handlers = {}
        instance._loops = []
        instance.__origin__ = origin
        instance.name = cls.strings.get("name", cls.__name__)
        bind(instance, executor)
        await hook(instance, "config_complete")
        developer = re.search(r"(?m)^\s*# ?meta developer: *([^\r\n]+)", source)
        version = getattr(mod, "__version__", None)
        if isinstance(version, (list, tuple)):
            version = ".".join(map(str, version))
        instance.__version__ = getattr(mod, "__version__", None)
        lang = executor.client._bridge.language.split()[0]
        commands, watchers = instance._commands, []
        for attr in dir(instance):
            if isinstance(getattr(cls, attr, None), property):
                continue
            method = getattr(instance, attr)
            if isinstance(method, loops.InfiniteLoop):
                instance._loops.append(method)
                continue
            if not callable(method):
                continue
            if getattr(method, "is_command", False) or attr.endswith("cmd"):
                cmd = attr.removesuffix("cmd").lower()
                if cmd in commands:
                    raise LoadError(f"duplicate command {cmd}")
                commands[cmd] = method
                flags = getattr(method, "filters", {})
                aliases = flags.get("aliases", flags.get("alias", []))
                for alias in ([aliases] if isinstance(aliases, str) else aliases):
                    alias = alias.lower()
                    if alias in commands:
                        raise LoadError(f"duplicate alias {alias}")
                    commands[alias] = method
            if attr.endswith("_inline_handler") or getattr(method, "is_inline_handler", False):
                name = attr.removesuffix("_inline_handler").lower()
                if name in instance.inline_handlers:
                    raise LoadError(f"duplicate inline handler {name}")
                instance.inline_handlers[name] = method
            if attr == "watcher" or getattr(method, "is_watcher", False):
                watchers.append(method)
        config = getattr(instance, "config", ModuleConfig())
        handlers = {name: instance.strings.get("_ihandle_doc_" + name) or
                    getattr(fn, "filters", {}).get(lang + "_doc") or inspect.getdoc(fn) or ""
                    for name, fn in instance.inline_handlers.items()}
        data = dict(class_name=cls.__name__, has_loops=bool(instance._loops), inline_handlers=handlers, manifest=dict(
            watchers=[dict(function=fn.__name__) for fn in watchers],
            help=dict(developer=developer[1].strip() if developer else None,
                      version=str(version) if version is not None else None),
            name=instance.name, description=instance.strings.get("_cls_doc") or inspect.getdoc(cls) or "",
            commands=[dict(name=k, function=k, permission={"mask": {"bits": getattr(v, "security", 1)}},
                           description=(
                instance.strings.get("_cmd_doc_" + k)
                or getattr(v, "filters", {}).get(lang + "_doc") or inspect.getdoc(v) or ""))
                      for k, v in commands.items()],
            **config.metadata()))
        encoded = json.dumps(data, allow_nan=False)
        _instances[key] = instance, commands, watchers
        return encoded
    except BaseException:
        sys.modules.pop(name, None)
        raise


async def dispatch(executor, action, token, source, message):
    if not telegram.enabled:
        raise LoadError("run scripts/prepare_python_tl.py first")
    key = executor.tg_id, token
    if action == "requirements":
        return dependency_plan(source)
    if action == "prepare_url":
        origin, source = json.loads(source)
        return await prepare(key, source, executor, origin)
    if action == "prepare":
        return await prepare(key, source, executor)
    instance, commands, watchers = _instances[key]
    try:
        if action in ("unload", "discard"):
            await loops.shutdown(instance)
        if action == "discard":
            return
        bind(instance, executor)
        if action in ("install", "restore"):
            instance._catalog = getattr(instance.client._bridge, "library_configs", None)
            for lib in instance._libraries.values():
                lib._publish(instance)
        await instance._sync_libraries()
        config = getattr(instance, "config", None)
        if config is not None:
            await config.flush()
        permitted = action in ("install", "restore") or bool(
            message and message.out and message.sender_id == executor.tg_id)
        handles = getattr(executor.client._bridge, "inline_handles", None)
        if handles is not None:
            instance.inline.retain(handles)
        manager = ui.current.set(instance.inline)
        scope = _can_invoke.set(permitted)
        try:
            result = await invoke_handler(instance, commands, watchers, action, source, message)
        finally:
            ui.current.reset(manager)
            _can_invoke.reset(scope)
        if config is not None:
            await config.flush()
        await instance._sync_libraries(refresh=False)
        if action in ("install", "restore"):
            for old, new in instance._pending_updates:
                instance._update_consumers(old, new)
            instance._pending_updates = None
        return result
    finally:
        if action in ("unload", "discard"):
            _instances.pop(key)
            sys.modules.pop(type(instance).__module__, None)


async def invoke_handler(instance, commands, watchers, action, source, message):
    if action == "activate_loops":
        instance._loop_registry = _current.get()
        registry = _current.set(LoopRegistry(instance))
        try:
            loops.activate(instance, instance.client._bridge.loop_bridge())
        finally:
            _current.reset(registry)
    elif action == "inline_unload":
        await instance.inline.unload(source)
    elif action == "unload":
        for unit in list(instance.inline.hooks):
            with contextlib.suppress(Exception):
                await instance.inline.unload(unit)
        await hook(instance, "on_unload")
    elif action in ("install", "restore"):
        if action == "install":
            await hook(instance, "on_dlmod")
        try:
            await hook(instance, "client_ready")
        except SelfSuspend as exc:
            instance.client._event_builders.clear()
            commands.clear()
            watchers.clear()
            return str(exc) or "SelfSuspend"
    elif action == "inline_query":
        return await instance.inline.query(source)
    elif action == "callback":
        return await instance.inline.dispatch(source)
    elif action == "command":
        instance._command_message = message
        instance._config_target = None
        try:
            fn = commands[source]
            if await matches(message, getattr(fn, "filters", {}), instance.get_prefix()):
                await fn(message)
            return instance._config_target
        finally:
            instance._command_message = None
    elif action in ("watch", "edited"):
        await instance.client.dispatch_message(message, action == "edited")
        if action == "edited":
            return
        for fn in watchers:
            if await matches(message, getattr(fn, "filters", {}), instance.get_prefix()):
                await fn(message)
    else:
        raise ValueError(action)
