"""Small Ataraxia module for checking the Python loader in Saved Messages."""
from ataraxiatl.tl.types import Message

from .. import loader, utils


@loader.tds
class PyEchoMod(loader.Module):
    """Проверка загрузки Python-модулей и форматирования HTML."""

    strings = {"name": "PyEcho", "empty": "Укажи текст после команды."}

    def __init__(self):
        self.config = loader.ModuleConfig(
            loader.ConfigValue("bold", True, "Выделять текст жирным",
                               validator=loader.validators.Boolean())
        )

    @loader.command()
    async def pyecho(self, message: Message):
        """<текст> — повторить текст с выбранным оформлением"""
        args = utils.get_args_raw(message)
        if not args:
            await utils.answer(message, self.strings("empty"))
            return
        text = utils.escape_html(args)
        await utils.answer(message, f"<b>{text}</b>" if self.config["bold"] else text)

    @loader.command()
    async def echocfg(self, message: Message):
        """Открыть настройки PyEcho"""
        await self.invoke("config", self.strings("name"), message=message)
