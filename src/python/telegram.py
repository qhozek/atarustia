"""Ataraxia TL objects and message methods using the existing Rust sender pool."""
import asyncio
import logging
import io
import os
import re
import sys
from pathlib import Path
from types import SimpleNamespace

SCHEMA_HASH = "0cf9e246f0178ffcae4b6c42af6034ecd797091e3ab856c2612a414810c768d7"
MAX_MEDIA = 32 * 1024 * 1024
enabled = False


def configure(root):
    global enabled, tl, types, utils, BinaryReader, EntityCache, Client, index
    cache = Path(root) / "atarustia-tl"
    if not cache.is_dir():
        return
    # The upstream loader reads os.environ on import. Do not call putenv in
    # the multithreaded Rust host or allow a runtime schema download.
    original = os.environ
    try:
        os.environ = dict(original, ATARAXIATL_SCHEMA_DIR=str(cache), ATARAXIATL_DYNAMIC_LAYER="0")
        import ataraxiatl as tl
        from ataraxiatl import types, utils
        from ataraxiatl.extensions import BinaryReader
        from ataraxiatl._updates.entitycache import EntityCache
        from ataraxiatl.tl import alltlobjects
        from ataraxiatl.client.buttons import ButtonMethods
        from ataraxiatl.client.chats import ChatMethods
        from ataraxiatl.client.bots import BotMethods
        from ataraxiatl.client.dialogs import DialogMethods
        from ataraxiatl.client.downloads import DownloadMethods
        from ataraxiatl.client.reactions import ReactionMethods
        from ataraxiatl._updates.messagebox import MessageBox
        from ataraxiatl.client.messageparse import MessageParseMethods
        from ataraxiatl.client.messages import MessageMethods
        from ataraxiatl.client.uploads import UploadMethods
        from ataraxiatl.client.users import UserMethods
        from ataraxiatl.client.updates import UpdateMethods
    finally:
        os.environ = original
    if (tl.__version__ != "1.52.0" or alltlobjects.LAYER != 230
            or alltlobjects.schema_info()["sha256"] != SCHEMA_HASH):
        raise RuntimeError("ataraxia-tl package or schema mismatch")
    for name, module in list(sys.modules.items()):
        if name == "ataraxiatl" or name.startswith("ataraxiatl."):
            for alias in ("telethon", "herokutl"):
                sys.modules[alias + name[len("ataraxiatl"):]] = module
    index = alltlobjects.flat_names()

    class Client(_Transport, MessageParseMethods, ButtonMethods, DownloadMethods):
        # Reuse the original request builders without constructing TelegramClient.
        _message_box_type = MessageBox
        on = UpdateMethods.on
        _add_handler = UpdateMethods.add_event_handler
        remove_event_handler = UpdateMethods.remove_event_handler
        list_event_handlers = UpdateMethods.list_event_handlers
        download_workers = upload_workers = 1
        _upload_parts = UploadMethods.upload_file
        _authorized = None
        is_user_authorized = UserMethods.is_user_authorized
        inline_query = BotMethods.inline_query
        get_drafts = DialogMethods.get_drafts
        iter_drafts = DialogMethods.iter_drafts
        edit_folder = DialogMethods.edit_folder
        get_admin_log = ChatMethods.get_admin_log
        iter_admin_log = ChatMethods.iter_admin_log
        set_default_reaction = ReactionMethods.set_default_reaction
        _get_input_dialog = UserMethods._get_input_dialog
        _get_input_notify = UserMethods._get_input_notify
        get_dialogs = DialogMethods.get_dialogs
        iter_dialogs = DialogMethods.iter_dialogs
        get_participants = ChatMethods.get_participants
        iter_participants = ChatMethods.iter_participants
        get_profile_photos = ChatMethods.get_profile_photos
        iter_profile_photos = ChatMethods.iter_profile_photos
        get_permissions = ChatMethods.get_permissions
        action = ChatMethods.action
        send_reaction = ReactionMethods.send_reaction
        get_reactions = ReactionMethods.get_reactions
        iter_reactions = ReactionMethods.iter_reactions
        get_available_reactions = ReactionMethods.get_available_reactions
        forward_messages = MessageMethods.forward_messages
        delete_messages = MessageMethods.delete_messages
        pin_message = MessageMethods.pin_message
        unpin_message = MessageMethods.unpin_message
        _pin = MessageMethods._pin
        send_read_acknowledge = MessageMethods.send_read_acknowledge
        send_message = MessageMethods.send_message
        edit_message = MessageMethods.edit_message
        get_messages = MessageMethods.get_messages
        iter_messages = MessageMethods.iter_messages
        _get_comment_data = MessageMethods._get_comment_data
        send_file = UploadMethods.send_file
        _file_to_media = UploadMethods._file_to_media
        _send_album = UploadMethods._send_album
        get_entity = UserMethods.get_entity
        _get_peer = UserMethods._get_peer

    enabled = True


def decode(data):
    with BinaryReader(bytes(data)) as reader:
        return reader.tgread_object()


def scope(source):
    from ataraxiatl.tl import alltlobjects, TLObject, TLRequest
    names = index.keys() & set(re.findall(r"\b[A-Za-z_]\w*\b", source))
    return dict(ataraxiatl=tl, telethon=tl, herokutl=tl, TLObject=TLObject, TLRequest=TLRequest,
                **{name: alltlobjects.resolve(index[name]) for name in names})


class _Loggers(dict):
    """Resolve TL loggers on first use, including modules imported after startup."""

    def __missing__(self, name):
        logger = logging.getLogger(name)
        self[name] = logger
        return logger


class _Transport:
    def __init__(self, bridge):
        self._bridge = bridge
        self._event_builders = []
        self._self_id = self.tg_id = bridge.owner
        self._mb_entity_cache = EntityCache(self_id=bridge.owner, self_bot=False)
        self._log = _Loggers()
        self._message_box = self._message_box_type(logging.getLogger("atarustia.dialogs"))
        self.parse_mode = "html"

    def add_event_handler(self, callback, event=None):
        start = len(self._event_builders)
        self._add_handler(callback, event)
        for builder, _ in self._event_builders[start:]:
            if type(builder) not in (tl.events.NewMessage, tl.events.MessageEdited):
                del self._event_builders[start:]
                raise NotImplementedError("only NewMessage and MessageEdited events are supported")

    def event_mask(self):
        mask = 0
        for builder, _ in self._event_builders:
            mask |= 2 if isinstance(builder, tl.events.MessageEdited) else 1
        return mask

    async def dispatch_message(self, message, edited):
        kind = tl.events.MessageEdited if edited else tl.events.NewMessage
        for builder, handler in tuple(self._event_builders):
            if type(builder) is not kind:
                continue
            if not builder.resolved:
                await builder.resolve(self)
            event = builder.Event(message)
            chat = message.input_chat
            event._set_client(self)
            message._input_chat = event._input_chat = chat
            if not await tl.helpers._maybe_await(builder.filter(event)):
                continue
            try:
                await handler(event)
            except tl.events.StopPropagation:
                break

    @property
    def loader(self):
        import bridge_plugins
        return bridge_plugins._current.get()

    @property
    def loop(self):
        return asyncio.get_running_loop()

    async def is_bot(self):
        return self._mb_entity_cache.self_bot

    async def __call__(self, request, *, ordered=False):
        if isinstance(request, (list, tuple)):
            # Execute serially on the shared session, preserving result order.
            return [await self(item) for item in request]
        if not isinstance(request, tl.tl.TLRequest):
            raise TypeError("expected a TLRequest")
        await request.resolve(self, utils)
        try:
            data, code, error = await asyncio.to_thread(self._bridge.invoke, bytes(request))
        except NotImplementedError as exc:
            raise NotImplementedError(f"{type(request).__name__}: {exc}") from exc
        if code:
            rpc = SimpleNamespace(error_code=code, error_message=error)
            raise tl.errors.rpc_message_to_error(rpc, request)
        with BinaryReader(bytes(data)) as reader:
            result = request.read_result(reader)
        if hasattr(result, "users") and hasattr(result, "chats"):
            self._mb_entity_cache.extend(result.users, result.chats)
        return result

    async def get_input_entity(self, peer):
        if peer is None:
            raise ValueError("chat missing from account cache and recent dialogs")
        if isinstance(peer, str):
            if peer.strip().lower() in ("me", "self"):
                return types.InputPeerSelf()
            username, invite = utils.parse_username(peer)
            if invite:
                info = await self(tl.functions.messages.CheckChatInviteRequest(username))
                if not isinstance(info, (types.ChatInviteAlready, types.ChatInvitePeek)):
                    raise ValueError("chat is not accessible to this account")
                return utils.get_input_peer(info.chat)
            target = "@" + username if username else peer.strip()
        elif isinstance(peer, int):
            target = str(peer)
        else:
            try:
                return utils.get_input_peer(peer)
            except TypeError:
                target = str(utils.get_peer_id(peer))
        try:
            return decode(await asyncio.to_thread(self._bridge.input_peer, target))
        except ValueError:
            if target.lstrip("-").isdigit():
                cached = self._mb_entity_cache.get(utils.get_peer_id(int(target), add_mark=False))
                if cached:
                    candidate = cached._as_input_peer()
                    if utils.get_peer_id(candidate) == int(target):
                        return candidate
            raise

    async def get_me(self, input_peer=False):
        me, = await self(tl.functions.users.GetUsersRequest([types.InputUserSelf()]))
        return utils.get_input_peer(me, allow_self=False) if input_peer else me

    async def get_peer_id(self, peer, add_mark=True):
        if isinstance(peer, str):
            peer = await self.get_input_entity(peer)
        if isinstance(peer, types.InputPeerSelf):
            return self._self_id
        return utils.get_peer_id(peer, add_mark=add_mark)

    async def _get_entity_from_string(self, name):
        return await self.get_entity(await self.get_input_entity(name))

    async def upload_file(self, file, *, workers=None, **options):
        if workers not in (None, 1):
            raise NotImplementedError("parallel upload workers")
        return await self._upload_parts(file, workers=1, **options)

    async def _download_web_document(self, *args, **kwargs):
        raise NotImplementedError("external web document downloads")

    async def _download_file(self, input_location, file=None, **kwargs):
        if file is None or file is bytes:
            size = kwargs.get("file_size") or utils._get_file_info(input_location).size
            if size and size > MAX_MEDIA:
                raise ValueError("in-memory download exceeds 32 MiB")
            # Upstream writes into BytesIO. Bound unknown sizes as well.
            target = _MemoryFile()
            await super()._download_file(input_location, target, **kwargs)
            return target.getvalue()
        return await super()._download_file(input_location, file, **kwargs)

    def _iter_download(self, file, *, offset=0, stride=None, limit=None,
                       chunk_size=None, request_size=512 * 1024, file_size=None,
                       dc_id=None, msg_data=None, cdn_redirect=None, workers=None,
                       _open_ended=False):
        if cdn_redirect:
            raise NotImplementedError("CDN redirects")
        info = utils._get_file_info(file)
        chunk = request_size if chunk_size is None else chunk_size
        stride = chunk if stride is None else stride
        if not 0 < chunk <= MAX_MEDIA or stride < chunk or offset < 0:
            raise ValueError("invalid download range")
        return _Parts(self._bridge, bytes(info.location), info.dc_id or dc_id,
                      file_size if file_size is not None else info.size,
                      offset, stride, chunk, limit)


class _MemoryFile(io.BytesIO):
    def write(self, data):
        if self.tell() + len(data) > MAX_MEDIA:
            raise ValueError("in-memory download exceeds 32 MiB")
        return super().write(data)


class _Parts:
    """Expose arbitrary Python ranges over aligned grammers file requests."""
    BLOCK = 512 * 1024

    def __init__(self, bridge, location, dc, size, offset, stride, chunk, limit):
        self.bridge, self.location, self.dc = bridge, location, dc
        self.size, self.offset, self.stride = size, offset, stride
        self.chunk, self.limit = chunk, limit
        self.index, self.data = -1, b""

    def __aiter__(self):
        return self

    async def __anext__(self):
        if self.limit is not None and self.limit <= 0:
            raise StopAsyncIteration
        data = bytearray()
        position = self.offset
        while len(data) < self.chunk and (self.size is None or position < self.size):
            index, start = divmod(position, self.BLOCK)
            if self.index != index:
                self.data = bytes(await asyncio.to_thread(
                    self.bridge.download_part, self.location, index, self.dc))
                self.index = index
                if len(self.data) < self.BLOCK:
                    self.size = index * self.BLOCK + len(self.data)
            take = min(len(self.data) - start, self.chunk - len(data))
            if self.size is not None:
                take = min(take, self.size - position)
            if take <= 0:
                break
            data.extend(self.data[start:start + take])
            position += take
        if not data:
            raise StopAsyncIteration
        self.offset += self.stride
        if self.limit is not None:
            self.limit -= 1
        return bytes(data)

    async def close(self):
        self.limit, self.data = 0, b""

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        await self.close()


async def message(client, data, reply=None):
    if data is None:
        return None
    value = decode(data[-1])
    chat = data[1]
    try:
        peer = await client.get_input_entity(chat)
    except ValueError:
        # Keep local fields usable even if the session lacks the access hash.
        peer = None
    value._finish_init(client, {}, peer)
    value._reply_message = reply
    return value
