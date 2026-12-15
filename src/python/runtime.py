"""Account-scoped Python execution. Telegram transport stays in Rust."""
import asyncio
import threading
import bridge_loops as loops
import json
import sys
from dataclasses import dataclass
from importlib.metadata import version
from pathlib import Path
from typing import NamedTuple

import bridge_eval
import bridge_plugins
import bridge_telegram as telegram


def configure(root):
    root = Path(root).resolve()
    if not sys.flags.isolated or not Path(sys.prefix).samefile(root):
        raise RuntimeError("CPython did not activate ATARUSTIA_PYTHON venv")
    import meval
    if version("meval") != "2.5" or not Path(meval.__file__).resolve().is_relative_to(root):
        raise RuntimeError("expected meval==2.5 in ATARUSTIA_PYTHON venv")
    telegram.configure(root)
    global _worker
    _worker = asyncio.new_event_loop()
    _worker.set_task_factory(loops.track_task)
    sys.stdout = bridge_eval.Output(sys.stdout)
    threading.Thread(target=_worker.run_forever, name="atarustia-asyncio", daemon=True).start()
    if telegram.enabled:
        bridge_plugins.configure()


class PeerUser(NamedTuple):
    user_id: int


class PeerChat(NamedTuple):
    chat_id: int


class PeerChannel(NamedTuple):
    channel_id: int


class User(NamedTuple):
    id: int
    first_name: str
    last_name: str | None
    username: str | None
    premium: bool


class Client:
    def __init__(self, bridge):
        self._bridge = bridge

    async def get_me(self):
        return User(*await asyncio.to_thread(self._bridge.get_me))


class Database:
    def __init__(self, bridge):
        self._bridge = bridge

    def get(self, owner, key, default=None):
        value = self._bridge.read(owner, key)
        return default if value is None else json.loads(value)


@dataclass(frozen=True)
class Message:
    id: int
    chat_id: int
    sender_id: int | None
    message: str
    out: bool
    reply_to_msg_id: int | None
    client: Client
    _reply: "Message | None"

    @property
    def text(self):
        return self.message

    raw_text = text

    @property
    def to_id(self):
        if self.chat_id > 0:
            return PeerUser(self.chat_id)
        if self.chat_id < -1_000_000_000_000:
            return PeerChannel(-self.chat_id - 1_000_000_000_000)
        return PeerChat(-self.chat_id)

    peer_id = to_id

    @property
    def is_reply(self):
        return self.reply_to_msg_id is not None

    async def get_reply_message(self):
        return self._reply


@dataclass(frozen=True)
class Module:
    name: str
    commands: tuple[str, ...]


class ModuleDatabase(Database):
    def set(self, owner, key, value):
        self._bridge.write(owner, key, json.dumps(value, allow_nan=False))


class InvocationBridge:
    """Stored client and database references resolve the caller's current transport."""
    def __init__(self, owner):
        self.owner = owner

    def __getattr__(self, key):
        current = loops.transport.get()
        if current.owner != self.owner:
            raise RuntimeError("foreign account context")
        return getattr(current, key)


class Executor:
    def __init__(self, bridge, modules, token):
        self.tg_id = bridge.owner
        previous = bridge_plugins.context_for(bridge.owner, token)
        if previous is not None:
            # client_ready may have stored references. Renew their invocation
            # lifetime without sharing them with another module or account.
            self.client, self.db = previous
            self.client._bridge = self.db._bridge = bridge
        else:
            self.client = (telegram.Client if telegram.enabled else Client)(bridge)
            self.db = (ModuleDatabase if token else Database)(bridge)
        self._client, self._db = self.client, self.db
        self._modules = {name.casefold(): Module(name, tuple(commands))
                         for name, commands in modules}

        self.allmodules = bridge_plugins.Registry(self)
        bridge_plugins._current.set(self.allmodules)

    def lookup(self, name):
        return self.allmodules.lookup(name)


async def cancellable(bridge, coroutine):
    task = asyncio.create_task(coroutine)
    while not task.done():
        if bridge.cancelled():
            task.cancel()
            break
        await asyncio.wait([task], timeout=0.05)
    return await task


async def invoke(bridge, source, current, replied, modules, action, token):
    loops.transport.set(bridge)
    executor = Executor(InvocationBridge(bridge.owner), modules, token)
    client = executor.client
    if action != "eval":
        try:
            msg = await telegram.message(client, current) if current else None
            value = await cancellable(bridge, bridge_plugins.dispatch(
                executor, action, token, source, msg))
            return bridge_eval.Evaluation("", value, "", None)
        except BaseException as exc:
            return bridge_eval.Evaluation("", None, "", f"{type(exc).__name__}: {exc}")
    scope = {}
    if telegram.enabled:
        reply = await telegram.message(client, replied)
        message = await telegram.message(client, current, reply)
        scope = telegram.scope(source or (reply.message if reply else "") or "")
    else:
        reply = Message(*replied[:-1], client, None) if replied is not None else None
        message = Message(*current[:-1], client, reply)
    return await cancellable(bridge, bridge_eval.evaluate(
        source, message=message, client=client, secrets={}, db=executor.db,
        lookup=executor.lookup, self=executor, **scope,
    ))


async def scoped(*args):
    group = set()
    loops.children.set(group)
    try:
        result = await invoke(*args)
        context = bridge_plugins.context_for(args[0].owner, args[-1])
        return result, context[0].event_mask() if context else 0
    finally:
        await loops.cancel_children(group)


def run(*args):
    return asyncio.run_coroutine_threadsafe(scoped(*args), _worker).result()
