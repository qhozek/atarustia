# scope: inline
"""Rich counter with manual input and a standalone inline query."""
from .. import loader, utils
from ..inline.types import InlineCall, InlineQuery


@loader.tds
class PyPanelMod(loader.Module):
    """Проверка Rich Screen, кнопок ввода и inline-запросов."""

    strings = {"name": "PyPanel"}

    def panel(self, value):
        screen = self.inline.screen()
        screen.add(
            "<b>Счётчик</b>",
            screen.table([["Значение", str(value)]]),
            screen.row(screen.tap("−1", self.step, value - 1),
                       screen.tap("+1", self.step, value + 1, style="primary")),
        )
        screen.keyboard([screen.input("Ввести", self.enter, "Выбери результат для ввода числа",
                                      value, icon="edit"), screen.close()])
        return screen

    @loader.command()
    async def pypanel(self, message):
        """Открыть счётчик с ручным вводом"""
        await self.inline.form("", message, rich_html=self.panel(0))

    async def step(self, call: InlineCall, value):
        await self.inline.show(call, self.panel(value))

    async def enter(self, call: InlineCall, text, previous):
        try:
            screen = self.panel(int(text))
        except ValueError:
            screen = self.panel(previous).warn("Введи целое число")
        await self.inline.show(call, screen)

    @loader.inline_handler()
    async def pytext(self, query: InlineQuery):
        """Выделить текст жирным"""
        text = query.args or "Atarustia"
        return {"title": "Жирный текст", "description": text,
                "message": f"<b>{utils.escape_html(text)}</b>"}
