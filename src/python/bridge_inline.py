"""Revision-local callback bindings for the Rust form manager."""
import asyncio
import contextvars
import inspect
import itertools
import json
import time
import re
import bridge_screens as screens
import html
import bridge_botapi as botapi

current = contextvars.ContextVar("inline_manager", default=None)


def media(value, kind):
    source = (dict(type="url", url=value) if value.startswith("https://")
              else dict(type="file_id", file_id=value))
    return dict(kind=kind, source=source)


def inline_result(item):
    if not isinstance(item, botapi.InlineQueryResult):
        return item
    data = dict(id=item.id, title=item.title, description=item.description,
                thumb=item.thumbnail_url, reply_markup=item.reply_markup)
    if item.type == "article":
        content = item.input_message_content
        if not isinstance(content, botapi.InputTextMessageContent):
            raise TypeError("expected InputTextMessageContent")
        text, mode = content.message_text, content.parse_mode
        field = "message"
    else:
        key = "file" if item.type == "document" else item.type
        data[key] = getattr(item, item.type + "_url")
        if getattr(item, "mime_type", None):
            data["mime_type"] = item.mime_type
        text, mode, field = item.caption or "", item.parse_mode, "caption"
    data[field] = text if (mode or "").lower() == "html" else html.escape(text, quote=False)
    return data


def keyboard_button(button):
    if not isinstance(button, botapi.InlineKeyboardButton):
        return button
    fields = ("text", "url", "switch_inline_query", "switch_inline_query_current_chat",
              "style", "disabled")
    spec = {key: getattr(button, key) for key in fields if getattr(button, key) is not None}
    if button.copy_text is not None:
        spec["copy"] = button.copy_text.text
    if button.icon_custom_emoji_id:
        spec["emoji_id"] = button.icon_custom_emoji_id
    return spec


class InlineQuery:
    def __init__(self, query):
        self.__dict__.update(query)
        self.from_user = botapi.User(**query["from_user"])
        self.args = (self.query.split(maxsplit=1) + [""])[1]
        self.inline_query = self
        self.results = None
        self.options = {}

    async def answer(self, results, **options):
        self.results = results
        self.options = {key: value for key, value in options.items() if value is not None}
        if "switch_pm_text" in self.options:
            self.options["button"] = dict(type="start", text=self.options.pop("switch_pm_text"),
                                          parameter=self.options.pop("switch_pm_parameter", "start"))
        return True


    @staticmethod
    def _get_res(title, description, thumbnail_url):
        return [dict(title=title, description=description, thumb=thumbnail_url,
                     message="😶‍🌫️ <i>There is nothing here...</i>")]

    # Original InlineQuery error cards, ataraxia/inline/types.py @ 49cfc85.
    async def e400(self):
        await self.answer(
            self._get_res(
                title="🚫 400",
                description=(
                    "Bad request. You need to pass right arguments, follow module's"
                    " documentation"
                ),
                thumbnail_url="https://img.icons8.com/color/344/swearing-male--v1.png",
            ),
            cache_time=0,
        )

    async def e403(self):
        await self.answer(
            self._get_res(
                title="🚫 403",
                description="You have no permissions to access this result",
                thumbnail_url="https://img.icons8.com/external-wanicon-flat-wanicon/344/external-forbidden-new-normal-wanicon-flat-wanicon.png",
            ),
            cache_time=0,
        )

    async def e404(self):
        await self.answer(
            self._get_res(
                title="🚫 404",
                description="No results found",
                thumbnail_url="https://img.icons8.com/external-justicon-flat-justicon/344/external-404-error-responsive-web-design-justicon-flat-justicon.png",
            ),
            cache_time=0,
        )

    async def e426(self):
        await self.answer(
            self._get_res(
                title="🚫 426",
                description="You need to update ataraxia before sending this request",
                thumbnail_url="https://img.icons8.com/fluency/344/approve-and-update.png",
            ),
            cache_time=0,
        )

    async def e500(self):
        await self.answer(
            self._get_res(
                title="🚫 500",
                description="Internal userbot error while processing request. More info in logs",
                thumbnail_url="https://img.icons8.com/external-vitaliy-gorbachev-flat-vitaly-gorbachev/344/external-error-internet-security-vitaliy-gorbachev-flat-vitaly-gorbachev.png",
            ),
            cache_time=0,
        )


class InlineMessage:
    def __init__(self, manager, unit, form):
        self.inline_manager = manager
        self.unit_id = unit
        self.form = form
        self.inline_message_id = None

    async def _change(self, operation, panel=None):
        data = json.dumps(dict(operation=operation, unit=self.unit_id, panel=panel))
        await asyncio.to_thread(self.inline_manager.module.client._bridge.inline_form, data)
        return True

    async def edit(self, text=None, reply_markup=None, **options):
        manager = self.inline_manager
        panel, handlers = manager.rebuild(self.form, text, reply_markup, options)
        await self._change("edit", panel)
        self.form = manager.remember(self.unit_id, panel, handlers, panel["access"]["force_me"])
        return self

    async def delete(self):
        return await self._change("delete")

    async def unload(self):
        return await self._change("unload")


class InlineCall(InlineMessage):
    def __init__(self, manager, unit, form, query):
        super().__init__(manager, unit, form)
        self.id = query["id"]
        self.from_user = botapi.User(**query["from_user"])
        self.message = query.get("message")
        self.inline_message_id = query.get("inline_message_id")
        self.chat_instance = query.get("chat_instance")
        self.data = query.get("data")
        self.result = {}

    async def answer(self, text=None, show_alert=False, url=None, cache_time=None):
        self.result["answer"] = dict(text=text, show_alert=bool(show_alert),
                                     url=url, cache_time=cache_time or 0)
        return True

    async def edit(self, text=None, reply_markup=None, **options):
        manager = self.inline_manager
        panel, handlers = manager.rebuild(self.form, text, reply_markup, options)
        self.form = manager.remember(self.unit_id, panel, handlers, panel["access"]["force_me"])
        self.result["edit"] = panel
        return self

    async def delete(self):
        self.result["close"] = "delete"
        return True

    async def unload(self):
        self.result["close"] = "unload"
        return True


class InlineManager:
    def __init__(self, module):
        self.module = module
        self.serial = itertools.count(1)
        self.handlers = {}
        self.hooks = {}

    async def unload(self, unit):
        hook = self.hooks.pop(unit, None)
        self.handlers = {k: record for k, record in self.handlers.items() if record[1] != unit}
        if hook is not None:
            result = hook()
            if inspect.isawaitable(result):
                await result

    def rebuild(self, form, text, markup, options):
        for key, value in form["access"].items():
            if options.get(key) is None:
                options[key] = value
        if text is None and not options.get("markdown") and not options.get("rich_html"):
            text = form["text"]
            if form["markdown"]:
                options["markdown"], text = text, ""
        options.setdefault("ttl", form["ttl_seconds"])
        return self.panel(text, markup, **options)

    @property
    def init_complete(self):
        return getattr(self.module.client._bridge, "inline_ready", False)

    def screen(self):
        bridge = self.module.client._bridge
        labels = {"inline.screen_close": "Закрыть", "inline.screen_back": "Назад"}
        return screens.Screen(premium=getattr(bridge, "premium", False),
                              translate=None if bridge.language.startswith("en") else labels.get)

    async def show(self, call, screen):
        if isinstance(call, InlineMessage):
            await call.edit(rich_html=screen)
            if isinstance(call, InlineCall) and call.data is not None and "answer" not in call.result:
                await call.answer(screen.toast, screen.alert)
            return call
        return await self.form("", call, rich_html=screen)

    async def query(self, payload):
        name, raw = json.loads(payload)
        query = InlineQuery(raw)
        result = await self.module.inline_handlers[name](query)
        if query.results is not None:
            result = query.results
        results = [result] if isinstance(result, (dict, botapi.InlineQueryResult)) else result or []
        if isinstance(results, (tuple, list)):
            results = [inline_result(item) for item in results]
        if (not isinstance(results, list) or len(results) > 50 or
                any(not isinstance(item, dict) or not any(k in item for k in
                    ("message", "photo", "gif", "video", "file", "audio")) for item in results)):
            await query.e500()
            results = query.results
        output = []
        for item in results:
            options = {k: item[k] for k in ("photo", "gif", "video", "file", "audio", "mime_type") if k in item}
            panel, handlers = self.panel(item.get("message", item.get("caption", "")),
                                         item.get("reply_markup"), **options)
            self.remember(None, panel, handlers, False)
            output.append(dict(id=item.get("id"), title=item.get("title") or name, description=item.get("description"),
                               thumb=item.get("thumb"), panel=panel))
        if query.options:
            return json.dumps(dict(results=output, options=dict(
                {"cache_time": 0, "is_personal": True}, **query.options)))
        return json.dumps(output)

    def button(self, spec, handlers, force_me):
        spec = keyboard_button(spec)
        b = dict(text=spec["text"] or "·", appearance=dict(style=spec.get("style") or "default",
                 emoji_id=int(spec["emoji_id"]) if spec.get("emoji_id") else None))
        action = spec.get("action")
        if spec.get("disabled"):
            b.update(kind="disabled")
        elif "url" in spec:
            b.update(kind="url", url=spec["url"])
        elif "copy" in spec:
            b.update(kind="copy", value=spec["copy"])
        elif "switch_inline_query" in spec or "switch_inline_query_current_chat" in spec:
            same = "switch_inline_query_current_chat" in spec
            b.update(kind="switch", same_chat=same,
                     query=spec["switch_inline_query_current_chat" if same else "switch_inline_query"])
        elif "input" in spec and callable(spec.get("handler")):
            handle = next(self.serial)
            handlers[handle] = dict(spec)
            b.update(kind="input", handle=handle, prompt=spec["input"],
                     force_me=bool(force_me or spec.get("force_me")))
        elif action in ("close", "unload", "answer") or callable(spec.get("callback")):
            handle = next(self.serial)
            handlers[handle] = dict(spec)
            b.update(kind="callback", handle=handle, force_me=bool(force_me or spec.get("force_me")))
        else:
            raise NotImplementedError("unsupported inline button")
        if b["kind"] in ("input", "callback"):
            b["access"] = dict(always_allow=list(spec.get("always_allow") or []),
                               disable_security=bool(spec.get("disable_security")))
        return b

    def panel(self, text, markup, *, rich_html=None, ttl=None, force_me=False,
              pages=None, gallery=None, close=False, **options):
        if options.get("location"):
            raise NotImplementedError("location forms are not supported")
        markdown = options.get("markdown")
        if isinstance(markdown, str):
            if text or rich_html is not None:
                raise ValueError("markdown cannot be combined with text or rich_html")
            text, markdown = markdown, True
        elif markdown and (not pages or markdown is not True):
            raise TypeError("expected Markdown text or a list with markdown=True")
        access = dict(always_allow=list(options.get("always_allow") or []),
                      force_me=bool(force_me), manual_security=bool(options.get("manual_security")),
                      disable_security=bool(options.get("disable_security")))
        handlers = {}
        taps = []
        if isinstance(rich_html, screens.Screen):
            screen = rich_html
            markup = markup if markup is not None else screen.markup
            def marker(match):
                spec = dict(screen.taps[match[1]])
                spec.setdefault("style", "link")
                taps.append(self.button(spec, handlers, force_me))
                return "{{atarustia:tap:%d}}" % (len(taps) - 1)
            rich_html = re.sub(r'<tg-button type="callback_data"[^>]* data="([a-f0-9]+)">.*?</tg-button>',
                               marker, screen.source, flags=re.S)
            text = screen.plain()[0] or "·"
        if isinstance(markup, botapi.InlineKeyboardMarkup):
            markup = markup.inline_keyboard
        rows = [markup] if isinstance(markup, dict) else markup or []
        if rows and isinstance(rows[0], dict):
            rows = [rows]
        buttons = [[self.button(b, handlers, force_me) for b in row] for row in rows]
        attachments = [media(options[k], kind) for k, kind in (
            ("photo", "photo"), ("gif", "animation"), ("file", "document"),
            ("video", "video"), ("audio", "audio")) if options.get(k)]
        if len(attachments) > 1:
            raise ValueError("expected one media attachment")
        if attachments and options.get("mime_type"):
            attachments[0]["mime_type"] = options["mime_type"]
        panel = dict(text=text or "", rich_html=rich_html, buttons=buttons, taps=taps,
                     markdown=bool(markdown), access=access,
                     pages=pages or [], gallery=gallery or [], close_button=close,
                     media=attachments[0] if attachments else None, ttl_seconds=ttl or 86400)
        return panel, handlers

    def retain(self, handles):
        # Rust commits or rolls back an edit after the handler returns.
        # Only its next snapshot knows which buttons actually survived.
        live = set(handles)
        self.handlers = {key: value for key, value in self.handlers.items() if key in live}

    def prune(self):
        now = time.monotonic()
        for key in [k for k, record in self.handlers.items() if record[0] <= now]:
            del self.handlers[key]

    def remember(self, unit, panel, handlers, force_me):
        self.prune()
        form = dict(panel, uid=unit, force_me=force_me)
        deadline = time.monotonic() + panel["ttl_seconds"]
        for handle, spec in handlers.items():
            self.handlers[handle] = deadline, unit, form, spec
        while len(self.handlers) > 8192:
            del self.handlers[next(iter(self.handlers))]
        return form

    async def form(self, text="", message=None, reply_markup=None, *, quiet=False, force_me=False, **options):
        if isinstance(message, InlineMessage):
            return await message.edit(text, reply_markup, **options)
        origin = getattr(self.module, "_command_message", None)
        if origin is None or message is not origin and message != origin.chat_id:
            raise ValueError("inline forms require the current command or its chat")
        hook = options.pop("on_unload", None)
        if hook is not None and not callable(hook):
            raise TypeError("on_unload must be callable")
        panel, handlers = self.panel(text, reply_markup, force_me=force_me, **options)
        panel["on_unload"] = hook is not None
        try:
            unit = await asyncio.to_thread(self.module.client._bridge.inline_form, json.dumps(panel))
        except RuntimeError:
            if quiet:
                return False
            raise
        if hook is not None:
            self.hooks[unit] = hook
        return InlineMessage(self, unit, self.remember(unit, panel, handlers, force_me))

    async def list(self, message, strings, *, custom_buttons=None, **options):
        if not strings:
            raise ValueError("empty list")
        return await self.form(strings[0], message, custom_buttons, pages=strings, close=True, **options)

    async def gallery(self, message, items, *, caption="", **options):
        if not items:
            raise ValueError("empty gallery")
        pages = caption if isinstance(caption, list) else []
        return await self.form(pages[0] if pages else caption, message, pages=pages, close=True,
                               gallery=[media(item, "photo") for item in items], **options)

    async def dispatch(self, payload):
        unit, handle, query = json.loads(payload)
        self.prune()
        _, expected, form, spec = self.handlers[handle]
        if expected is not None and expected != unit:
            raise ValueError("wrong form")
        call = InlineCall(self, unit, dict(form, uid=unit), query)
        action = spec.get("action")
        if "input" in spec:
            result = spec["handler"](call, query["value"], *spec.get("args", ()), **spec.get("kwargs", {}))
            if inspect.isawaitable(result):
                await result
        elif action == "answer":
            await call.answer(spec["message"], spec.get("show_alert"))
        elif action == "close":
            await call.delete()
        elif action == "unload":
            await call.unload()
        else:
            result = spec["callback"](call, *spec.get("args", ()), **spec.get("kwargs", {}))
            if inspect.isawaitable(result):
                await result
        return json.dumps(call.result)
