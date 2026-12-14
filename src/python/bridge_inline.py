"""Revision-local callback bindings for the Rust form manager."""
import asyncio
import contextvars
import inspect
import itertools
import json
import time
from types import SimpleNamespace

current = contextvars.ContextVar("inline_manager", default=None)


def media(value, kind):
    source = (dict(type="url", url=value) if value.startswith("https://")
              else dict(type="file_id", file_id=value))
    return dict(kind=kind, source=source)


class InlineMessage:
    def __init__(self, manager, unit, form):
        self.inline_manager = manager
        self.unit_id = unit
        self.form = form
        self.inline_message_id = None


class InlineCall(InlineMessage):
    def __init__(self, manager, unit, form, query):
        super().__init__(manager, unit, form)
        self.id = query["id"]
        self.from_user = SimpleNamespace(**query["from_user"])
        self.message = query.get("message")
        self.inline_message_id = query.get("inline_message_id")
        self.chat_instance = query.get("chat_instance")
        self.data = query.get("data")
        self.result = {}

    async def answer(self, text=None, show_alert=False, **kwargs):
        self.result["answer"] = [text or "", bool(show_alert)]
        return True

    async def edit(self, text=None, reply_markup=None, **options):
        manager = self.inline_manager
        panel, handlers = manager.panel(
            text if text is not None else self.form["text"], reply_markup,
            ttl=self.form["ttl_seconds"], force_me=self.form["force_me"], **options)
        manager.remember(self.unit_id, panel, handlers, self.form["force_me"])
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

    @property
    def init_complete(self):
        return getattr(self.module.client._bridge, "inline_ready", False)

    def button(self, spec, handlers, force_me):
        b = dict(text=spec["text"], appearance=dict(style=spec.get("style") or "default",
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
        elif action in ("close", "unload", "answer") or callable(spec.get("callback")):
            handle = next(self.serial)
            handlers[handle] = dict(spec)
            b.update(kind="callback", handle=handle, force_me=bool(force_me or spec.get("force_me")))
        else:
            raise NotImplementedError("unsupported inline button")
        return b

    def panel(self, text, markup, *, rich_html=None, ttl=None, force_me=False,
              pages=None, gallery=None, close=False, **options):
        if any(options.get(key) for key in ("markdown", "location", "on_unload", "always_allow",
                                            "manual_security", "disable_security")):
            raise NotImplementedError("unsupported form option")
        handlers = {}
        rows = [markup] if isinstance(markup, dict) else markup or []
        if rows and isinstance(rows[0], dict):
            rows = [rows]
        buttons = [[self.button(b, handlers, force_me) for b in row] for row in rows]
        attachments = [media(options[k], kind) for k, kind in (
            ("photo", "photo"), ("gif", "animation"), ("file", "document"),
            ("video", "video"), ("audio", "audio")) if options.get(k)]
        if len(attachments) > 1:
            raise ValueError("expected one media attachment")
        panel = dict(text=text or "", rich_html=rich_html, buttons=buttons,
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

    async def form(self, text, message, reply_markup=None, *, quiet=False, force_me=False, **options):
        if isinstance(message, InlineCall):
            return await message.edit(text, reply_markup, **options)
        origin = getattr(self.module, "_command_message", None)
        if origin is None or message is not origin and message != origin.chat_id:
            raise ValueError("inline forms require the current command or its chat")
        panel, handlers = self.panel(text, reply_markup, force_me=force_me, **options)
        try:
            unit = await asyncio.to_thread(self.module.client._bridge.inline_form, json.dumps(panel))
        except RuntimeError:
            if quiet:
                return False
            raise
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
        if expected != unit:
            raise ValueError("wrong form")
        call = InlineCall(self, unit, form, query)
        action = spec.get("action")
        if action == "answer":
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
