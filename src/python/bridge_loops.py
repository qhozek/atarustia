"""Per-instance Ataraxia loop jobs, hosted by the embedded asyncio worker."""
import asyncio
import contextvars
import logging
import math

log = logging.getLogger(__name__)
# Each invocation has a separate bridge lifetime, including across asyncio.to_thread.
transport = contextvars.ContextVar("atarustia_transport")
children = contextvars.ContextVar("atarustia_children", default=None)


class StopLoop(Exception):
    pass


def track_task(loop, coro, **kwargs):
    task = asyncio.Task(coro, loop=loop, **kwargs)
    ctx = kwargs.get("context")
    group = children.get() if ctx is None else ctx.get(children)
    if group is not None:
        group.add(task)
        task.add_done_callback(group.discard)
    return task


async def cancel_children(group):
    while pending := [task for task in group if not task.done()]:
        for task in pending:
            task.cancel()
        await asyncio.gather(*pending, return_exceptions=True)


class InfiniteLoop:
    def __init__(self, func, interval, autostart, wait_before, stop_clause):
        if not math.isfinite(interval) or interval < 0:
            raise ValueError("loop interval must be finite and non-negative")
        self.func = func
        self.interval = interval
        self.autostart = autostart
        self._wait_before = wait_before
        self._stop_clause = stop_clause
        self.status = False
        self.module_instance = None
        self._task = None
        self._pending = None
        self._context = None
        self._closed = False

    def __get__(self, obj, owner=None):
        if obj is None:
            return self
        bound = type(self)(self.func, self.interval, self.autostart,
                           self._wait_before, self._stop_clause)
        bound.module_instance = obj
        obj.__dict__[self._name] = bound
        return bound

    def __set_name__(self, owner, name):
        self._name = name

    def activate(self, context):
        self._context = context
        pending, self._pending = self._pending, None
        if pending is not None:
            self.start(*pending[0], **pending[1])
        elif self.autostart:
            self.start()

    def start(self, *args, **kwargs):
        if self._closed or self._pending is not None or self._task and not self._task.done():
            return
        if self._context is None:
            # client_ready may request a start before Rust has committed the module.
            self._pending = args, kwargs
            return
        self._task = asyncio.create_task(self.actual_loop(*args, **kwargs),
                                         name=self.func.__qualname__, context=self._context.copy())
        self.status = True
        self._task.add_done_callback(self._finished, context=self._context.copy())

    def _finished(self, task):
        if self._task is task:
            self.status = False
            self._task = None
        if not task.cancelled() and task.exception() is not None:
            log.error("Loop %s exited with %s", self.func.__qualname__,
                      type(task.exception()).__name__)

    def stop(self, *args, **kwargs):
        self._pending = None
        self.status = False
        stopped = asyncio.get_running_loop().create_future()
        task = self._task
        if task is None or task.done() or task is asyncio.current_task():
            stopped.set_result(True)
        else:
            task.add_done_callback(lambda _: not stopped.done() and stopped.set_result(True))
            if not task.cancelling():
                task.cancel()
        return stopped

    async def actual_loop(self, *args, **kwargs):
        instance = self.module_instance
        clause = self._stop_clause if isinstance(self._stop_clause, str) else None
        group = set()
        children.set(group)
        try:
            if clause:
                instance.set(clause, True)
            while self.status:
                if self._wait_before:
                    await asyncio.sleep(self.interval)
                if instance.client._bridge.cancelled() or clause and not instance.get(clause, False):
                    break
                try:
                    if getattr(instance, "_libraries", None):
                        await instance._sync_libraries()
                    await self.func(instance, *args, **kwargs)
                    if hasattr(instance, "config"):
                        await instance.config.flush()
                    if getattr(instance, "_libraries", None):
                        await instance._sync_libraries(refresh=False)
                except StopLoop:
                    break
                except Exception as exc:
                    log.warning("Loop %s failed with %s, retrying after interval",
                                self.func.__qualname__, type(exc).__name__)
                if self.status and not self._wait_before:
                    await asyncio.sleep(self.interval)
        finally:
            self.status = False
            await cancel_children(group)


def loop(interval=5, autostart=False, wait_before=False, stop_clause=None):
    return lambda fn: InfiniteLoop(fn, interval, autostart, wait_before, stop_clause)


def activate(instance, bridge):
    ctx = contextvars.copy_context()
    ctx.run(children.set, None)
    ctx.run(transport.set, bridge)
    instance._loop_bridge = bridge
    for job in instance._loops:
        job.activate(ctx)


async def shutdown(instance):
    jobs = instance._loops
    for job in jobs:
        job._closed = True
    try:
        if jobs:
            await asyncio.gather(*(job.stop() for job in jobs))
    finally:
        bridge = getattr(instance, "_loop_bridge", None)
        if bridge is not None:
            bridge.cancel_background()
        for job in jobs:
            job._context = None
        instance._loop_registry = None
        instance._loop_bridge = None
