# scope: inline
"""A separate counter for each inline form."""
from .. import loader
from ..inline.types import InlineCall


@loader.tds
class PyMenuMod(loader.Module):
    """Проверка кнопок и редактирования inline-форм."""

    strings = {"name": "PyMenu"}

    def buttons(self, value):
        return [
            [{"text": "−1", "callback": self.change, "args": (value - 1,)},
             {"text": "+1", "callback": self.change, "args": (value + 1,), "style": "primary"}],
            [{"text": "Закрыть", "action": "close"}],
        ]

    @loader.command()
    async def pymenu(self, message):
        """Открыть счётчик"""
        await self.inline.form("<b>Счётчик</b> · 0", message, self.buttons(0), ttl=600)

    async def change(self, call: InlineCall, value):
        await call.edit(f"<b>Счётчик</b> · {value}", reply_markup=self.buttons(value))
        await call.answer()
