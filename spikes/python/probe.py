"""Synthetic fixtures only. No account login, external module imports or user input."""

import asyncio
import sys
import sysconfig
from pathlib import Path
from time import perf_counter_ns

import meval
import orjson
from bridge_eval import Output, evaluate


class Client:
    def __init__(self, invocation):
        self.invocation = invocation

    async def double(self, number, delay_ms=0):
        loop = asyncio.get_running_loop()
        future = loop.create_future()

        def complete(identity, value):
            if future.cancelled():
                return
            if value is None:
                future.set_exception(OverflowError("Rust u64 overflow"))
            else:
                future.set_result((identity, value))

        ticket = self.invocation.submit(number, delay_ms, loop, complete)
        try:
            return await future
        finally:
            if future.cancelled():
                ticket.cancel()


class Message:
    to_id = 123

    def __init__(self, text, reply=None):
        self.text = self.message = text
        self.reply = reply

    async def get_reply_message(self):
        return self.reply

    def stringify(self):
        return self.text


async def eval_fixtures(a, b):
    async def check(code, client=a, **scope):
        return await evaluate(code, message=Message("!e", Message("6\xa0* 7")),
                              client=client, secrets={"demo": "***", "demo-long": "<mask>"},
                              **scope)

    code = "print(n)\nidentity, value = await c.double(n, 5)\nprint(value)\n(identity, value)"
    results = await asyncio.gather(check(code, a, n=17), check(code, b, n=21))
    assert results == [
        (code, "((1, 'alpha', 101), 34)", "17\n34\n", None),
        (code, "((2, 'beta', 202), 42)", "21\n42\n", None),
    ], results
    assert await check("") == ("6 * 7", "42", "", None)
    assert (await check("m is event is message and c is client and r is reply and chat == 123")).result == "True"
    assert (await check("m")).result == "!e"
    assert (await check("0")).result == "0"
    assert (await check("print('hello')")).result is None
    failed = await check("print('demo')\nraise ValueError('demo-long')")
    assert "demo" not in repr(failed) and failed.stdout == "***\n"
    assert "ValueError: <mask>" in failed.error
    assert "SyntaxError" in (await check("if")).error
    waiting = asyncio.create_task(check("await c.double(1, 60000)"))
    await asyncio.sleep(0)
    waiting.cancel()
    try:
        await waiting
    except asyncio.CancelledError:
        pass
    else:
        raise AssertionError("evaluation swallowed cancellation")
    return await check("print('ok')\nawait c.double(21)")


async def drained(context, capacity):
    while context.available() != capacity:
        await asyncio.sleep(0.001)


async def fixtures(first, second, capacity):
    a, b = Client(first), Client(second)
    original = sys.stdout
    output = Output(original)
    sys.stdout = output
    try:
        evaluation = await eval_fixtures(a, b)
    finally:
        sys.stdout = original

    try:
        await a.double(2**63)
    except OverflowError as error:
        assert str(error) == "Rust u64 overflow"
    else:
        raise AssertionError("overflow did not propagate")

    # Saturate the shared queue, cancel all pending timers and reuse every slot.
    await drained(first, capacity)
    tasks = [asyncio.create_task(a.double(i, 60_000)) for i in range(capacity)]
    await asyncio.sleep(0)
    try:
        await b.double(1)
    except RuntimeError as error:
        assert str(error) == "bridge queue full"
    else:
        raise AssertionError("queue was not bounded")
    finally:
        for task in tasks:
            task.cancel()
    cancelled = await asyncio.gather(*tasks, return_exceptions=True)
    assert all(isinstance(exc, asyncio.CancelledError) for exc in cancelled)
    await asyncio.wait_for(drained(first, capacity), 2)

    for offset in range(0, capacity * 32, capacity):
        numbers = range(offset, offset + capacity)
        results = await asyncio.gather(*(b.double(i) for i in numbers))
        assert results == [((2, "beta", 202), i * 2) for i in numbers]
        await drained(first, capacity)

    samples = []
    for i in range(1000):
        start = perf_counter_ns()
        result = await a.double(i)
        samples.append(perf_counter_ns() - start)
        assert result == ((1, "alpha", 101), i * 2)
    await drained(first, capacity)
    samples.sort()
    print("roundtrip_ns n=1000", *(f"p{p}={samples[p*10-1]}" for p in (50, 95, 99)))
    return evaluation


def run(root, first, second, capacity):
    assert sys.flags.isolated and sys.flags.no_user_site and not sys.flags.optimize
    assert Path(sys.prefix).samefile(root) and sys.prefix != sys.base_prefix
    for module in (orjson, meval):
        assert Path(module.__file__).resolve().is_relative_to(root.resolve())
    assert orjson.dumps({"answer": 42}) == b'{"answer":42}'
    assert orjson.__version__ == "3.11.7"
    print(sysconfig.get_platform(), sys.version.split()[0], "orjson", orjson.__version__)
    return asyncio.run(asyncio.wait_for(fixtures(first, second, capacity), 30))
