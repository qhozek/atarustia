"""A local counter. Only the command sends a reply."""
from .. import loader, utils


@loader.tds
class PyLoopMod(loader.Module):
    """Проверка фонового цикла без автоматических сообщений."""

    strings = {"name": "PyLoop"}

    async def client_ready(self):
        self.ticks = 0

    @loader.loop(interval=1, autostart=True, wait_before=True)
    async def counter(self):
        self.ticks += 1

    @loader.command()
    async def pyloop(self, message):
        """[start | stop] — показать счётчик, запустить или остановить цикл"""
        action = utils.get_args_raw(message).strip().lower()
        if action == "start":
            self.counter.start()
        elif action == "stop":
            await self.counter.stop()
        status = "работает" if self.counter.status else "остановлен"
        await utils.answer(message, f"<b>Цикл {status}</b> · <code>{self.ticks}</code>")
