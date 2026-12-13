"""Ataraxia evaluation for trusted, owner-provided code. This is not a sandbox."""

import contextvars
import io
import sys
import traceback
from contextlib import suppress
from typing import List, NamedTuple, Optional, Union

from meval import meval


class Evaluation(NamedTuple):
    source: str
    result: str | None
    stdout: str
    error: str | None


class Output:
    def __init__(self, stream):
        self.stream = contextvars.ContextVar("stdout", default=stream)

    def write(self, text):
        return self.stream.get().write(text)

    def flush(self):
        self.stream.get().flush()

    def __getattr__(self, key):
        return getattr(self.stream.get(), key)


async def evaluate(source, *, message, client, secrets, **scope):
    reply = await message.get_reply_message()
    if not source and reply and reply.text:
        source = reply.message
    source = source.replace("\xa0", " ")
    replacements = sorted(secrets.items(), key=lambda item: -len(item[0]))

    def censor(text):
        for secret, mask in replacements:
            if secret:
                text = text.replace(secret, mask)
        return text

    if not isinstance(sys.stdout, Output):
        raise RuntimeError("install the task-local stdout router before evaluation")
    router = sys.stdout
    capture = io.StringIO()
    token = router.stream.set(capture)
    result = error = None
    try:
        value = await meval(
            source, globals(), message=message, event=message, m=message,
            reply=reply, r=reply, chat=message.to_id, client=client, c=client,
            Optional=Optional, List=List, Union=Union, **scope,
        )
        if callable(getattr(value, "stringify", None)):
            with suppress(Exception):
                value = str(value.stringify())
        if value or not capture.getvalue():
            result = censor(str(value))
    except Exception:
        error = censor(traceback.format_exc())
    finally:
        router.stream.reset(token)
    return Evaluation(censor(source), result, censor(capture.getvalue()), error)
