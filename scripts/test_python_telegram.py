"""Offline: run the real ataraxia-tl builders against synthetic MTProto replies."""
import asyncio
import io
from pathlib import Path
import struct
import sys
import unittest
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src/python"))
import telegram as api

api.configure(sys.prefix)
if not api.enabled:
    if __name__ != "__main__":
        raise unittest.SkipTest("requires a prepared ataraxia-tl environment")
    raise RuntimeError("run prepare_python_tl.py first")
from ataraxiatl import types as t, functions as f, errors


class Transport:
    owner = 42
    too_long = 'Long output'

    def __init__(self):
        self.requests = []

    def validate_config(self, spec, value):
        # The embedded Rust test exercises validation and writes.
        return value

    def input_peer(self, target):
        if target in ("42", "me"):
            return bytes(t.InputPeerSelf())
        if target in ("@example", "23"):
            return bytes(t.InputPeerUser(23, 55))
        raise ValueError(target)

    def invoke(self, data):
        request = api.decode(data)
        self.requests.append(request)
        if isinstance(request, (f.upload.SaveFilePartRequest, f.upload.SaveBigFilePartRequest)):
            return struct.pack("<I", 0x997275b5), 0, ""
        if isinstance(request, f.PingRequest):
            return bytes(t.Pong(11, request.ping_id)), 0, ""
        if isinstance(request, f.messages.SetTypingRequest):
            return struct.pack("<I", 0x997275b5), 0, ""
        if isinstance(request, f.users.GetUsersRequest):
            users = [t.User(42, is_self=True) if isinstance(x, t.InputUserSelf)
                     else t.User(x.user_id, first_name="Ada") for x in request.id]
            return struct.pack("<II", 0x1cb5c415, len(users)) + b"".join(map(bytes, users)), 0, ""
        if isinstance(request, f.updates.GetStateRequest):
            result = t.updates.State(10, 0, None, 2, 0)
        elif isinstance(request, f.messages.GetAllDraftsRequest):
            draft = t.UpdateDraftMessage(peer=t.PeerUser(23), draft=t.DraftMessage("pending", None))
            result = t.Updates([draft], [t.User(23, access_hash=55)], [], None, 1)
        elif isinstance(request, f.messages.GetInlineBotResultsRequest):
            result = t.messages.BotResults(10, [], 30, [])
        elif isinstance(request, f.channels.GetAdminLogRequest):
            result = t.channels.AdminLogResults([], [], [])
        elif isinstance(request, f.folders.EditPeerFoldersRequest):
            result = t.Updates([], [], [], None, 1)
        elif isinstance(request, f.messages.GetDialogsRequest):
            dialog = t.Dialog(t.PeerUser(999), 8, 0, 0, 0, 0, 0, 0, t.PeerNotifySettings())
            user = t.User(999, access_hash=77, first_name="Test")
            result = t.messages.Dialogs([dialog], [], [], [user])
        elif isinstance(request, f.photos.GetUserPhotosRequest):
            result = t.photos.Photos([], [])
        elif isinstance(request, (f.messages.UpdatePinnedMessageRequest,
                                  f.messages.SendReactionRequest)):
            result = t.Updates([], [], [], None, 1)
        elif isinstance(request, (f.messages.ReadHistoryRequest, f.messages.DeleteMessagesRequest)):
            result = t.messages.AffectedMessages(1, 1)
        elif isinstance(request, f.messages.ForwardMessagesRequest):
            msg = t.Message(13, t.PeerUser(23), message="copy", out=True)
            result = t.Updates([t.UpdateMessageID(13, request.random_id[0]),
                                t.UpdateNewMessage(msg, 1, 1)], [], [], None, 1)
        elif isinstance(request, (f.messages.GetHistoryRequest, f.messages.GetMessagesRequest,
                                  f.messages.SearchRequest)):
            msg = t.Message(7, t.PeerUser(23), message="prior", out=True)
            result = t.messages.Messages(messages=[msg], chats=[], users=[], topics=[])
        elif isinstance(request, f.messages.SendMessageRequest):
            result = t.UpdateShortSentMessage(11, 1, 1, None, out=True)
        elif isinstance(request, f.messages.EditMessageRequest):
            if request.message == "unchanged":
                return b"", 400, "MESSAGE_NOT_MODIFIED"
            msg = t.Message(request.id, t.PeerUser(23), message=request.message, out=True)
            result = t.Updates([t.UpdateEditMessage(msg, 1, 1)], [], [], None, 1)
        elif isinstance(request, f.messages.SendMediaRequest):
            msg = t.Message(12, t.PeerUser(23), message=request.message, out=True)
            result = t.Updates([t.UpdateMessageID(12, request.random_id),
                                t.UpdateNewMessage(msg, 1, 1)], [], [], None, 1)
        else:
            raise NotImplementedError("not a fixture")
        return bytes(result), 0, ""

    def download_part(self, source, part, dc):
        location = api.decode(source)
        if isinstance(location, t.InputPeerPhotoFileLocation):
            assert location.photo_id == 177 and dc == 2
            return b"avatar"
        assert location.id == 101
        start = part * 512 * 1024
        return getattr(self, "payload", b"sample")[start:start + 512 * 1024]


class TelegramTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.transport = Transport()
        self.client = api.Client(self.transport)
        msg = t.Message(8, t.PeerUser(23), from_id=t.PeerUser(42), message="test", out=True)
        self.msg = await api.message(self.client, (8, 23, 42, "test", True, None, bytes(msg)))

    async def test_lazy_loggers(self):
        import logging
        client = api.Client(self.transport)
        self.assertFalse(client._log)
        name = "ataraxiatl.client.downloads"
        self.assertIs(client._log[name], logging.getLogger(name))
        self.assertEqual(list(client._log), [name])
        self.assertIsNot(client._log, self.client._log)

    async def test_module_invocation(self):
        from types import SimpleNamespace
        sys.modules["bridge_telegram"] = api
        import plugins
        plugins.configure()
        seen = []
        self.transport.prefix, self.transport.language = "!", "ru"
        self.transport.mark_invoked = lambda chat, mid: seen.append((chat, mid))
        self.transport.active_plugins = []
        aliases = {"shortcut": "echo fixed", "cycle": "cycle"}
        db = SimpleNamespace(get=lambda ns, k, v: aliases if k == "aliases" else v)
        executor = SimpleNamespace(client=self.client, db=db, tg_id=42, _modules={})
        scope = plugins._current.set(plugins.Registry(executor))
        try:
            for token, source in enumerate(("""
from .. import loader
class EchoMod(loader.Module):
    async def echocmd(self, message):
        self.received = message.raw_text
""", """
from .. import loader
class CallerMod(loader.Module):
    async def callcmd(self, message):
        await self.invoke("shortcut", "more", message=message)
    async def change_cmd(self, message):
        await self.lookup("EchoMod").invoke("echo", "edit", message=message, edit=True)
"""), 11):
                await plugins.dispatch(executor, "prepare", token, source, None)
                self.transport.active_plugins.append(token)
            registry = plugins.Registry(executor)
            plugins._current.set(registry)
            echo = registry.lookup("EchoMod")
            await plugins.dispatch(executor, "command", 12, "call", self.msg)
            self.assertEqual(echo.received, "!echo fixed more")
            await plugins.dispatch(executor, "command", 12, "change_", self.msg)
            self.assertEqual(echo.received, "!echo edit")
            self.assertEqual(seen, [(23, 11), (23, 8)])
            with self.assertRaisesRegex(ValueError, "alias cycle"):
                registry.dispatch("cycle")
            count = len(self.transport.requests)
            self.msg.out = False
            with self.assertRaises(PermissionError):
                await plugins.dispatch(executor, "command", 12, "change_", self.msg)
            self.assertEqual(len(self.transport.requests), count)
        finally:
            for token in self.transport.active_plugins:
                await plugins.dispatch(executor, "discard", token, "", None)
            plugins._current.reset(scope)

    async def test_reply_respond_edit(self):
        reply = await self.msg.reply("<b>abc</b>")
        self.assertIsInstance(reply, t.Message)
        self.assertEqual(reply.id, 11)
        request = self.transport.requests[-1]
        self.assertEqual(request.reply_to.reply_to_msg_id, 8)
        self.assertEqual(request.message, "abc")
        self.assertIsInstance(request.entities[0], t.MessageEntityBold)
        await self.msg.respond("plain", silent=True)
        self.assertIsNone(self.transport.requests[-1].reply_to)
        self.assertTrue(self.transport.requests[-1].silent)
        updated = await self.msg.edit("edited")
        self.assertEqual((updated.id, updated.message), (8, "edited"))
        with self.assertRaises(errors.MessageNotModifiedError):
            await self.msg.edit("unchanged")

    async def test_entities_and_namespace(self):
        from telethon.tl.types import Message
        from herokutl.tl.functions.updates import GetStateRequest
        from telethon.errors import MessageNotModifiedError
        self.assertIsInstance(self.msg, Message)
        self.assertIs(MessageNotModifiedError, errors.MessageNotModifiedError)
        self.assertIs(api.scope("GetUsersRequest")["GetUsersRequest"], f.users.GetUsersRequest)
        self.assertEqual((await self.client(GetStateRequest())).pts, 10)
        self.assertEqual((await self.client.get_me()).id, 42)
        self.assertEqual((await self.client.get_entity("@example")).first_name, "Ada")
        self.assertEqual((await self.client.get_entity(23)).id, 23)
        self.assertEqual((await self.client.send_message("me", "ok")).chat_id, 42)

    async def test_module_answers(self):
        sys.modules["bridge_telegram"] = api
        import plugins
        self.msg.message = "!foo 👍 test"
        self.msg.entities = [t.MessageEntityBold(8, 4)]
        self.assertEqual(plugins.get_args_html(self.msg), "👍 <strong>test</strong>")
        self.assertEqual(self.msg.entities[0].offset, 8)
        self.assertEqual(plugins.get_args_split_by("!foo a, b;c", [",", ";"]), ["a","b","c"])
        await plugins.answer(self.msg, markdown="# Heading")
        self.assertEqual(self.transport.requests[-1].rich_message.markdown, "# Heading")
        await plugins.answer(self.msg, b"example", filename="test.bin")
        self.assertEqual(self.transport.requests[-2].media.file.name, "test.bin")
        self.assertIsInstance(self.transport.requests[-1], f.messages.DeleteMessagesRequest)
        await plugins.answer(self.msg, "<b>" + "x" * 4096 + "</b>")
        self.assertEqual(self.transport.requests[-2].media.file.name, "command_result.txt")
        self.assertEqual(self.transport.requests[-3].bytes, b"x" * 4096)
        self.assertEqual((await self.client.get_entity("https://t.me/Example")).id, 23)

    async def test_requirements_are_read_without_running_source(self):
        import json
        sys.modules["bridge_telegram"] = api
        import plugins
        plan = json.loads(plugins.dependency_plan(
            '# requires: atarustia-fixture==1.0 meval==2.5\n'
            '"""\n# requires: ignored-fixture\n"""\nraise RuntimeError("never run")'))
        self.assertEqual(plan["missing"], ["atarustia-fixture==1.0"])
        self.assertIn("meval==2.5", plan["pins"])
        for bad in ["--upgrade", "pkg@https://invalid.example/a.whl", "meval>9999", "aiogram"]:
            with self.subTest(bad=bad), self.assertRaises((ValueError, plugins.LoadError)):
                plugins.dependency_plan("# requires: " + bad)

    async def test_external_module(self):
        from types import SimpleNamespace
        sys.modules["bridge_telegram"] = api
        import plugins
        plugins.configure()
        self.transport.prefix = "!"
        self.transport.language = "ru"
        db = SimpleNamespace(get=lambda ns, key, default: default)
        executor = SimpleNamespace(client=self.client, db=db, tg_id=42, lookup=lambda name: None)
        source = (Path(__file__).resolve().parents[1] / "examples/PyEcho.py").read_text(
            encoding="utf-8")
        self.msg.message = "!pyecho <test>"

        async def run(action, arg=""):
            return await plugins.dispatch(executor, action, 1, arg, self.msg)

        await run("prepare", source)
        try:
            await run("install")
            await run("command", "pyecho")
            edit = self.transport.requests[-1]
            self.assertIsInstance(edit, f.messages.EditMessageRequest)
            self.assertEqual(edit.message, "<test>")
            self.assertIsInstance(edit.entities[0], t.MessageEntityBold)
            self.assertEqual(await run("command", "echocfg"), "PyEcho")
        finally:
            await run("unload")
        self.assertNotIn((42, 1), plugins._instances)

    async def test_inline_module(self):
        import json
        from types import SimpleNamespace
        sys.modules["bridge_telegram"] = api
        import plugins
        plugins.configure()
        panels = []
        def deliver(payload):
            panels.append(json.loads(payload))
            return str(len(panels))

        self.transport.inline_form = deliver
        self.transport.prefix = "!"
        self.transport.language = "ru"
        db = SimpleNamespace(get=lambda ns, key, default: default)
        executor = SimpleNamespace(client=self.client, db=db, tg_id=42)
        source = """
# scope: inline
from .. import loader, utils
from ..inline.types import InlineCall, InlineMessage

class MenuMod(loader.Module):
    strings = {"name": "Menu"}

    @loader.command()
    async def menu(self, message):
        assert self.inline.init_complete
        form = await utils.answer(message, "Counter", reply_markup=[
            [{"text": "+", "callback": self.press, "args": (2,),
              "kwargs": {"by": 3}, "style": "primary", "force_me": True}],
            [{"text": "Close", "action": "close"}]])
        assert isinstance(form, InlineMessage)
        await self.inline.list(message, ["one", "two"], ttl=90)
        await self.inline.gallery(message, ["https://example.org/a.jpg", "https://example.org/b.jpg"])

    async def press(self, call: InlineCall, value, *, by):
        assert call.from_user.id == 42 and not hasattr(call, "chat_id")
        await call.answer("Done", show_alert=True)
        await call.edit(str(value + by), reply_markup={"text":"Help","action":"answer","message":"OK"})
"""
        async def run(action, arg=""):
            return await plugins.dispatch(executor, action, 77, arg, self.msg)
        with self.assertRaises(plugins.LoadError):
            await run("prepare", source)
        self.transport.inline_ready = True
        await run("prepare", source)
        try:
            await run("install")
            await run("command", "menu")
            button = panels[0]["buttons"][0][0]
            self.assertTrue(button["force_me"])
            self.assertEqual(button["appearance"]["style"], "primary")
            self.assertEqual(panels[1]["pages"], ["one", "two"])
            self.assertEqual(panels[1]["ttl_seconds"], 90)
            self.assertEqual(len(panels[2]["gallery"]), 2)
            async def click(button, unit="1"):
                query = dict(id="123", from_user=dict(id=42))
                data = json.dumps([unit, button["handle"], query])
                return json.loads(await run("callback", data))
            with self.assertRaises(ValueError):
                await click(button, "2")
            effect = await click(button)
            self.assertEqual(effect["answer"]["text"], "Done")
            self.assertTrue(effect["answer"]["show_alert"])
            self.assertEqual(effect["edit"]["text"], "5")
            help_button = effect["edit"]["buttons"][0][0]
            self.assertEqual((await click(help_button))["answer"]["text"], "OK")
            self.assertEqual((await click(panels[0]["buttons"][1][0]))["close"], "delete")
        finally:
            await run("unload")
        with self.assertRaises(KeyError):
            await click(button)

        panels.clear()
        source = (Path(__file__).resolve().parents[1] / "examples/PyMenu.py").read_text(
            encoding="utf-8")
        await run("prepare", source)
        try:
            await run("install")
            await run("command", "pymenu")
            self.transport.inline_handles = [1, 2, 3]
            edit = (await click(panels[0]["buttons"][0][1]))["edit"]
            self.assertTrue(edit["text"].endswith("1"))
            self.transport.inline_handles = [4, 5, 6]
            with self.assertRaises(KeyError):
                await click(panels[0]["buttons"][0][1])
            edit = (await click(edit["buttons"][0][0]))["edit"]
            self.assertTrue(edit["text"].endswith("0"))
        finally:
            await run("unload")

    async def test_rich_panel_input_and_inline_queries(self):
        import json
        from types import SimpleNamespace
        sys.modules["bridge_telegram"] = api
        import plugins
        plugins.configure()
        panels = []
        self.transport.inline_ready = True
        self.transport.inline_form = lambda raw: panels.append(json.loads(raw)) or "panel"
        self.transport.prefix, self.transport.language = "!", "ru"
        db = SimpleNamespace(get=lambda ns, key, default: default)
        executor = SimpleNamespace(client=self.client, db=db, tg_id=42)
        source = (Path(__file__).resolve().parents[1] / "examples/PyPanel.py").read_text(
            encoding="utf-8")
        source += """
    async def typed_inline_handler(self, query):
        from ..inline.botapi import (InlineQueryResultArticle, InputTextMessageContent,
                                     InlineKeyboardMarkup, InlineKeyboardButton)
        await query.answer([InlineQueryResultArticle(id="one", title="Search",
            input_message_content=InputTextMessageContent(message_text=query.args),
            reply_markup=InlineKeyboardMarkup(inline_keyboard=[
                [InlineKeyboardButton(text="More",switch_inline_query_current_chat="typed ")]]))])

    async def missing_inline_handler(self, query):
        await query.e404()

    async def alt_inline_handler(self, query):
        await query.answer([{"message": query.args, "reply_markup": {"text":"OK",
                            "action":"answer","message":"done"}},
                            {"photo":"https://example.org/a.jpg","caption":"test"}])
"""
        async def run(action, arg=""):
            return await plugins.dispatch(executor, action, 91, arg, self.msg)
        async def press(button, unit="panel", **options):
            query = dict(id="1", from_user=dict(id=42), **options)
            return json.loads(await run("callback", json.dumps([unit, button["handle"], query])))
        async def search(name):
            query = dict(id="2", from_user=dict(id=42), query=name+" <hello> world", offset="")
            return json.loads(await run("inline_query", json.dumps([name, query])))
        info = json.loads(await run("prepare", source))
        try:
            self.assertEqual(set(info["inline_handlers"]), {"pytext", "alt", "missing", "typed"})
            await run("install")
            await run("command", "pypanel")
            panel = panels[0]
            self.assertIn("{{atarustia:tap:1}}", panel["rich_html"])
            self.assertEqual(panel["taps"][1]["appearance"]["style"], "primary")
            self.assertEqual(panel["buttons"][0][0]["kind"], "input")
            edit = (await press(panel["taps"][1], data="token"))["edit"]
            self.assertIn("<td>1</td>", edit["rich_html"])
            edit = (await press(edit["buttons"][0][0], value="123"))["edit"]
            self.assertIn("<td>123</td>", edit["rich_html"])
            edit = (await press(edit["buttons"][0][0], value="oops"))["edit"]
            self.assertIn("Введи целое число", edit["rich_html"])
            self.assertIn("<td>123</td>", edit["rich_html"])
            typed, = await search("typed")
            self.assertEqual(typed["panel"]["text"], "&lt;hello&gt; world")
            self.assertEqual(typed["panel"]["buttons"][0][0]["kind"], "switch")
            result, = await search("pytext")
            self.assertEqual(result["panel"]["text"], "<b>&lt;hello&gt; world</b>")
            self.assertEqual((await search("missing"))["results"][0]["title"], "🚫 404")
            article, photo = await search("alt")
            self.assertEqual(photo["panel"]["media"]["kind"], "photo")
            outcome = await press(article["panel"]["buttons"][0][0], unit="article")
            self.assertEqual(outcome["answer"]["text"], "done")
        finally:
            await run("unload")

    async def test_inline_lifecycle_markdown_and_options(self):
        import json
        from types import SimpleNamespace
        sys.modules["bridge_telegram"] = api
        import plugins
        plugins.configure()
        panels = []
        self.transport.inline_ready = True
        self.transport.inline_form = lambda raw: panels.append(json.loads(raw)) or "m"
        self.transport.prefix, self.transport.language = "!", "ru"
        db = SimpleNamespace(get=lambda ns, key, default: default)
        executor = SimpleNamespace(client=self.client, db=db, tg_id=42)
        source = """
from .. import loader
class MarkdownMod(loader.Module):
    strings = {"name":"Markdown"}
    closed = 0

    async def cleanup(self):
        self.closed += 1

    @loader.command()
    async def panel(self, message):
        form = await self.inline.form(message=message, markdown="# Start",
            on_unload=self.cleanup, always_allow=[101], force_me=True, ttl=20,
            reply_markup={"text":"A", "callback":self.click, "always_allow":[102]})
        await form.edit(markdown="**Ready**", reply_markup={"text":"B","callback":self.click})

    async def click(self, call):
        await call.answer("Done", cache_time=3, url="https://example.org")
        await call.edit(markdown="# Last", always_allow=[], force_me=False)

    @loader.inline_handler()
    async def nextpage(self, query):
        await query.answer([{"message":query.offset}], cache_time=5, is_personal=True,
                           next_offset="3", switch_pm_text="More", switch_pm_parameter="more")
"""
        async def run(action, arg=""):
            return await plugins.dispatch(executor, action, 92, arg, self.msg)
        await run("prepare",source)
        try:
            await run("install")
            await run("command","panel")
            first, change = panels
            self.assertTrue(first["markdown"] and first["on_unload"])
            self.assertEqual(first["buttons"][0][0]["access"]["always_allow"], [102])
            self.assertEqual(change["operation"], "edit")
            updated = change["panel"]
            self.assertTrue(updated["access"]["force_me"])
            self.assertEqual(updated["access"]["always_allow"], [101])
            button = updated["buttons"][0][0]
            args = ["m",button["handle"],dict(id="1", from_user=dict(id=42))]
            result = json.loads(await run("callback",json.dumps(args)))
            self.assertEqual(result["answer"]["cache_time"],3)
            self.assertEqual(result["edit"]["access"]["always_allow"],[])
            self.assertFalse(result["edit"]["access"]["force_me"])
            query = dict(id="1",from_user=dict(id=42),query="nextpage",offset="2")
            raw = await run("inline_query",json.dumps(["nextpage",query]))
            answer = json.loads(raw)
            self.assertEqual(answer["options"]["next_offset"],"3")
            self.assertEqual(answer["options"]["button"]["parameter"],"more")
            self.assertEqual(answer["results"][0]["panel"]["text"],"2")
            instance = plugins._instances[(42,92)][0]
            await run("inline_unload","m")
            await run("inline_unload","m")
            self.assertEqual(instance.closed,1)
            self.assertFalse(instance.inline.handlers)
            await run("command","panel")
        finally:
            await run("unload")
        self.assertEqual(instance.closed,2)

    async def test_loader_loops(self):
        import bridge_loops as loops
        from types import SimpleNamespace
        sys.modules["bridge_telegram"] = api
        import plugins
        plugins.configure()
        from ataraxia import loader
        from ataraxia.types import StopLoop

        self.assertIs(loader.StopLoop, StopLoop)
        class Counter:
            def __init__(self):
                self.client = SimpleNamespace(_bridge=SimpleNamespace(cancelled=lambda: False))
                self.values, self.calls = {}, []
                self.get, self.set = self.values.get, self.values.__setitem__
                self.ready = asyncio.Event()
                self.cleaned = asyncio.Event()
                self._loops = [self.poll, self.manual]

            @loader.loop(.01, wait_before=True, autostart=True, stop_clause="enabled")
            async def poll(self):
                self.calls.append(loops.transport.get())
                if len(self.calls) == 1:
                    raise RuntimeError("retry")
                raise StopLoop

            @loader.loop()
            async def manual(self, n, *, label):
                self.calls.append((n, label))
                self.ready.set()
                try:
                    await asyncio.sleep(60)
                finally:
                    self.cleaned.set()

        one, two = Counter(), Counter()
        self.assertIsInstance(one.poll, loader.InfiniteLoop)
        self.assertIsNot(one.poll, two.poll)
        self.assertEqual(one.manual.interval, 5)
        first = SimpleNamespace(cancel_background=lambda: None)
        second = SimpleNamespace(cancel_background=lambda: None)
        self.assertFalse(one.poll.status)
        with self.assertLogs("bridge_loops", level="WARNING"):
            loops.activate(one, first)
            loops.activate(two, second)
            await asyncio.sleep(0)
            self.assertTrue(one.poll.status)
            self.assertTrue(one.get("enabled"))
            self.assertFalse(one.calls)
            two.set("enabled", False)
            await asyncio.wait_for(asyncio.gather(one.poll._task, two.poll._task), 2)
        self.assertEqual(one.calls, [first, first])
        self.assertFalse(two.calls)
        self.assertFalse(one.poll.status)
        one.manual.start(3, label="first")
        one.manual.start(4, label="ignored")
        await asyncio.wait_for(one.ready.wait(), 2)
        await one.manual.stop()
        self.assertTrue(one.cleaned.is_set())
        self.assertFalse(one.manual.status)
        self.assertTrue(await one.manual.stop())
        one.ready.clear()
        one.cleaned.clear()
        one.manual.start(5, label="restart")
        await asyncio.wait_for(one.ready.wait(), 2)
        await loops.shutdown(one)
        await loops.shutdown(two)
        self.assertTrue(one.cleaned.is_set())
        self.assertEqual(one.calls[2:], [(3,"first"), (5,"restart")])
        one.manual.start(6, label="unloaded")
        self.assertFalse(one.manual.status)

    async def test_pyloop_example(self):
        import json
        from types import SimpleNamespace
        sys.modules["bridge_telegram"] = api
        import plugins
        plugins.configure()
        self.transport.prefix, self.transport.language = "!", "ru"
        self.transport.loop_bridge = lambda: self.transport
        self.transport.cancelled = lambda: False
        self.transport.cancel_background = lambda: None
        executor = SimpleNamespace(client=self.client, db=SimpleNamespace(
            get=lambda ns, key, default: default), tg_id=42)
        source = (Path(__file__).resolve().parents[1] / "examples/PyLoop.py").read_text(
            encoding="utf-8")

        async def run(action, arg=""):
            return await plugins.dispatch(executor, action, 93, arg, self.msg)

        info = json.loads(await run("prepare", source))
        self.assertTrue(info["has_loops"])
        instance = plugins._instances[(42, 93)][0]
        self.transport.active_plugins = [93]
        executor._modules = {}
        scope = plugins._current.set(plugins.Registry(executor))
        try:
            await run("install")
            self.assertFalse(instance.counter.status)
            await run("activate_loops")
            async with asyncio.timeout(3):
                while not instance.ticks:
                    await asyncio.sleep(.02)
            self.msg.message = "!pyloop stop"
            await run("command", "pyloop")
            self.assertFalse(instance.counter.status)
            self.assertIn("остановлен", self.transport.requests[-1].message)
            self.msg.message = "!pyloop start"
            await run("command", "pyloop")
            self.assertTrue(instance.counter.status)
            self.assertIn("работает", self.transport.requests[-1].message)
        finally:
            await run("unload")
        plugins._current.reset(scope)
        self.assertFalse(instance.counter.status)

    async def test_history(self):
        history = await self.client.get_messages(23, limit=1)
        self.assertEqual(history[0].message, "prior")
        item = await self.client.get_messages(23, ids=7)
        self.assertEqual(item.id, 7)

    async def test_missing_peer(self):
        msg = t.Message(9, t.PeerUser(999), message="local", out=True)
        obj = await api.message(self.client, (9, 999, 42, "local", True, None, bytes(msg)))
        self.assertEqual(obj.raw_text, "local")
        await obj.reply("resolved from dialogs")
        self.assertIsInstance(self.transport.requests[0], f.messages.GetDialogsRequest)
        self.assertEqual(self.transport.requests[-1].peer.access_hash, 77)
        self.assertEqual((await self.client.get_input_entity(999)).access_hash, 77)

    async def test_new_and_edited_messages(self):
        from ataraxiatl import events
        seen = []

        @self.client.on(events.NewMessage(outgoing=True, pattern="te(st)", chats=[23]))
        async def receive(event):
            seen.append((event.id, event.pattern_match.group(1)))
            self.assertEqual((await event.get_input_chat()).user_id, 23)

        async def edit(event):
            seen.append(event.raw_text)
            self.client.remove_event_handler(edit)

        self.client.add_event_handler(edit, events.MessageEdited)
        self.assertEqual(self.client.event_mask(), 3)
        await self.client.dispatch_message(self.msg, False)
        await self.client.dispatch_message(self.msg, True)
        await self.client.dispatch_message(self.msg, True)
        self.assertEqual(self.client.event_mask(), 1)
        self.assertEqual(seen, [(8, "st"), "test"])
        self.assertEqual((await self.client(f.PingRequest(123))).ping_id, 123)

    async def test_typing_and_batch(self):
        self.assertIs(self.client.loop, asyncio.get_running_loop())
        self.assertFalse(await self.client.is_bot())
        async with self.client.action(23, "typing"):
            for _ in range(50):
                if self.transport.requests:
                    break
                await asyncio.sleep(.01)
        self.assertIsInstance(self.transport.requests[0].action, t.SendMessageTypingAction)
        self.assertIsInstance(self.transport.requests[-1].action, t.SendMessageCancelAction)
        states = await self.client([f.updates.GetStateRequest(), f.updates.GetStateRequest()])
        self.assertEqual([x.pts for x in states], [10, 10])

    async def test_message_methods(self):
        await self.msg.mark_read()
        self.assertEqual(self.transport.requests[-1].max_id, 8)
        await self.msg.pin()
        self.assertTrue(self.transport.requests[-1].silent)
        await self.msg.unpin()
        self.assertTrue(self.transport.requests[-1].unpin)
        await self.msg.react("👍")
        self.assertEqual(self.transport.requests[-1].reaction[0].emoticon, "👍")
        forwarded = await self.msg.forward_to(23)
        self.assertEqual(forwarded.id, 13)
        await self.msg.delete()
        self.assertEqual(self.transport.requests[-1].id, [8])

    async def test_search_and_photos(self):
        results = await self.client.get_messages(23, search="prior", limit=1)
        self.assertEqual(results[0].id, 7)
        self.assertEqual(self.transport.requests[-1].q, "prior")
        self.assertEqual(await self.client.get_profile_photos(23), [])
        self.assertEqual((await self.client.get_dialogs())[0].id, 999)
        self.assertEqual((await self.client.get_participants(23))[0].id, 23)

    async def test_file_ranges_and_profile(self):
        self.transport.payload = b"a" * (512 * 1024) + b"bcdefg"
        location = t.InputDocumentFileLocation(101, 55, b"", "")
        stream = self.client.iter_download(location, offset=512 * 1024 - 2,
                                           chunk_size=3, stride=4)
        self.assertEqual([x async for x in stream], [b"aab", b"def"])
        with self.assertRaises(ValueError):
            await self.client.download_file(location, bytes, file_size=api.MAX_MEDIA + 1)
        user = t.User(23, access_hash=77, photo=t.UserProfilePhoto(177, 2))
        self.assertEqual(await self.client.download_profile_photo(user, bytes), b"avatar")

    async def test_drafts_and_queries(self):
        self.assertTrue(await self.client.is_user_authorized())
        self.assertEqual((await self.client.get_drafts())[0].raw_text, "pending")
        self.assertEqual(await self.client.inline_query(23, "example"), [])
        self.assertEqual(await self.client.get_admin_log(t.InputPeerChannel(20, 2)), [])
        await self.client.edit_folder(23, 1)
        self.assertEqual(self.transport.requests[-1].folder_peers[0].folder_id, 1)

    async def test_upload_parts(self):
        progress = []
        handle = await self.client.upload_file(
            io.BytesIO(b"x" * 8193), file_name="example.bin", part_size_kb=4,
            progress_callback=lambda n, total: progress.append((n, total)))
        self.assertEqual(handle.parts, 3)
        self.assertEqual(progress, [(4096, 8193), (8192, 8193), (8193, 8193)])
        self.assertEqual([x.file_part for x in self.transport.requests], [0, 1, 2])

    async def test_media(self):
        stream = io.BytesIO(b"sample")
        stream.name = "note.txt"
        sent = await self.client.send_file(23, stream, caption="copy", force_document=True)
        self.assertEqual(self.transport.requests[-2].bytes, b"sample")
        self.assertEqual(self.transport.requests[-1].media.file.name, "note.txt")
        self.assertEqual((sent.id, sent.message), (12, "copy"))
        self.msg.media = t.MessageMediaDocument(document=t.Document(
            101, 55, b"", None, "text/plain", 6, 2, []))
        progress = []
        self.assertEqual(await self.msg.download_media(
            bytes, progress_callback=lambda n, total: progress.append((n, total))), b"sample")
        self.assertEqual(progress, [(6, 6)])
        target = io.BytesIO()
        await self.client.download_media(self.msg.document, target)
        self.assertEqual(target.getvalue(), b"sample")
        with tempfile.TemporaryDirectory() as directory:
            saved = await self.msg.download_media(Path(directory) / "download.txt")
            self.assertEqual(Path(saved).read_bytes(), b"sample")


if __name__ == "__main__":
    unittest.main()
