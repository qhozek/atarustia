"""Inline result objects from xenside/ataraxia inline/botapi.py @ 49cfc85 (AGPL-3.0-only)."""
import typing


class BotApiObject:
    _fields: typing.ClassVar[typing.Tuple[str, ...]] = ()
    _defaults: typing.ClassVar[typing.Dict[str, typing.Any]] = {}

    def __init_subclass__(cls, fields: str = "", **kwargs):
        super().__init_subclass__(**kwargs)
        inherited = tuple(
            name
            for base in reversed(cls.__mro__[1:])
            for name in base.__dict__.get("_fields", ())
        )
        cls._fields = tuple(dict.fromkeys((*inherited, *fields.split())))

    def __init__(self, **kwargs):
        for name in self._fields:
            setattr(self, name, kwargs.pop(name, self._defaults.get(name)))

        for name, value in kwargs.items():
            setattr(self, name, value)

        self._bot = None

    @property
    def bot(self) -> "InlineBot":
        if self._bot is None:
            raise RuntimeError(
                "This object is not bound to a bot instance, use `.as_(bot)`"
            )

        return self._bot

    def as_(self, bot: "InlineBot"):
        self._bot = bot
        return self

    def __repr__(self) -> str:
        return "{}({})".format(
            type(self).__name__,
            ", ".join(
                f"{name}={getattr(self, name)!r}"
                for name in self._fields
                if getattr(self, name, None) is not None
            ),
        )


class User(
    BotApiObject,
    fields=(
        "id is_bot first_name last_name username language_code is_premium"
        " added_to_attachment_menu can_join_groups can_read_all_group_messages"
        " supports_inline_queries"
    ),
):
    @property
    def full_name(self) -> str:
        return " ".join(filter(None, (self.first_name, self.last_name)))

    @property
    def url(self) -> str:
        return f"tg://user?id={self.id}"

    def mention_html(self, name: typing.Optional[str] = None) -> str:
        from html import escape

        return f'<a href="{self.url}">{escape(name or self.full_name)}</a>'


class CopyTextButton(BotApiObject, fields="text"):
    pass


class InlineKeyboardButton(
    BotApiObject,
    fields=(
        "text url callback_data web_app login_url switch_inline_query"
        " switch_inline_query_current_chat switch_inline_query_chosen_chat"
        " copy_text callback_game pay style icon_custom_emoji_id disabled"
    ),
):
    pass


class InlineKeyboardMarkup(BotApiObject, fields="inline_keyboard"):
    def __init__(self, **kwargs):
        super().__init__(**kwargs)
        if self.inline_keyboard is None:
            self.inline_keyboard = []


class InputMessageContent(BotApiObject):
    pass


class InputTextMessageContent(
    InputMessageContent,
    fields="message_text parse_mode entities link_preview_options disable_web_page_preview",
):
    pass


class InlineQueryResult(
    BotApiObject,
    fields=(
        "type id reply_markup input_message_content title description caption"
        " parse_mode caption_entities show_caption_above_media thumbnail_url"
        " thumbnail_width thumbnail_height"
    ),
):
    pass


class InlineQueryResultArticle(InlineQueryResult, fields="url hide_url"):
    _defaults = {"type": "article"}


class InlineQueryResultPhoto(InlineQueryResult, fields="photo_url photo_width photo_height"):
    _defaults = {"type": "photo"}


class InlineQueryResultGif(
    InlineQueryResult,
    fields="gif_url gif_width gif_height gif_duration thumbnail_mime_type",
):
    _defaults = {"type": "gif"}


class InlineQueryResultVideo(
    InlineQueryResult,
    fields="video_url mime_type video_width video_height video_duration",
):
    _defaults = {"type": "video"}


class InlineQueryResultAudio(
    InlineQueryResult,
    fields="audio_url performer audio_duration",
):
    _defaults = {"type": "audio"}


class InlineQueryResultDocument(InlineQueryResult, fields="document_url mime_type"):
    _defaults = {"type": "document"}
