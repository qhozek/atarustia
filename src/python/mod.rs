//! Owner-only CPython executor. One interpreter thread for the process, no session duplication.
mod initialize;
pub(crate) mod inline;
pub(crate) mod plugins;
mod transport;
use grammers_client::tl::Serializable;

use crate::{commands::Context, database::Database, dispatcher::Grep};
use anyhow::{Result, anyhow, ensure};
use grammers_client::{Client, message::Message};
use pyo3::{exceptions::PyRuntimeError, prelude::*, types::PyModule};
use std::{
    ffi::CString,
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot},
};
use tokio_util::sync::CancellationToken;

type MessageData = (i32, i64, Option<i64>, String, bool, Option<i32>, Vec<u8>);
type UserData = (i64, String, Option<String>, Option<String>, bool);
type Modules = Vec<(String, Vec<String>)>;

fn snapshot(message: &Message) -> MessageData {
    (
        message.id(),
        message.peer_id().bot_api_dialog_id_unchecked(),
        message
            .sender_id()
            .map(|id| id.bot_api_dialog_id_unchecked()),
        message.text().into(),
        message.outgoing(),
        message.reply_to_message_id(),
        message.raw.to_bytes(),
    )
}

#[pyclass(frozen)]
#[derive(Clone)]
struct Bridge {
    #[pyo3(get)]
    owner: i64,
    #[pyo3(get)]
    prefix: String,
    #[pyo3(get)]
    language: String,
    #[pyo3(get)]
    active_plugins: Vec<u64>,
    seen: Arc<std::sync::Mutex<crate::dispatcher::Seen>>,
    libraries: PathBuf,
    library_configs: plugins::LibraryConfigs,
    allow_library_fetch: bool,
    #[pyo3(get)]
    inline_ready: bool,
    #[pyo3(get)]
    premium: bool,
    #[pyo3(get)]
    inline_handles: Option<Vec<u64>>,
    forms: Option<mpsc::Sender<inline::Request>>,
    client: Client,
    peer_cache: Arc<grammers_session::storages::ErasedSession>,
    db: Arc<Database>,
    runtime: Handle,
    cancel: CancellationToken,
    background: Option<CancellationToken>,
}

pub(crate) struct Evaluation {
    pub source: String,
    pub result: Option<String>,
    pub stdout: String,
    pub error: Option<String>,
}

struct Job {
    bridge: Bridge,
    source: String,
    message: Option<MessageData>,
    action: &'static str,
    token: u64,
    reply: Option<MessageData>,
    modules: Modules,
    result: oneshot::Sender<Result<(Evaluation, u8)>>,
}

fn load(py: Python<'_>, root: PathBuf) -> PyResult<Py<PyAny>> {
    let evaluator = CString::new(include_str!("evaluator.py")).unwrap();
    PyModule::from_code(py, &evaluator, c"evaluator.py", c"bridge_eval")?;
    let telegram = CString::new(include_str!("telegram.py")).unwrap();
    PyModule::from_code(py, &telegram, c"telegram.py", c"bridge_telegram")?;
    let screens = CString::new(include_str!("bridge_screens.py")).unwrap();
    PyModule::from_code(py, &screens, c"bridge_screens.py", c"bridge_screens")?;
    let api = CString::new(include_str!("bridge_botapi.py")).unwrap();
    PyModule::from_code(py, &api, c"bridge_botapi.py", c"bridge_botapi")?;
    let inline = CString::new(include_str!("bridge_inline.py")).unwrap();
    PyModule::from_code(py, &inline, c"bridge_inline.py", c"bridge_inline")?;
    let loops = CString::new(include_str!("bridge_loops.py")).unwrap();
    PyModule::from_code(py, &loops, c"bridge_loops.py", c"bridge_loops")?;
    let plugins = CString::new(include_str!("plugins.py")).unwrap();
    PyModule::from_code(py, &plugins, c"plugins.py", c"bridge_plugins")?;
    let source = CString::new(include_str!("runtime.py")).unwrap();
    let module = PyModule::from_code(py, &source, c"runtime.py", c"atarustia_runtime")?;
    module.getattr("configure")?.call1((root,))?;
    Ok(module.getattr("run")?.unbind())
}

fn worker(executable: PathBuf, mut queue: mpsc::Receiver<Job>) {
    // SAFETY: the OnceLock creates a single owner before any PyO3 calls. Keep
    // CPython alive for the lifetime of the process, including account restarts.
    let entry = unsafe { initialize::initialize(&executable) }
        .map_err(|error| error.to_string())
        .and_then(|(root, _)| Python::attach(|py| load(py, root).map_err(|e| e.to_string())));
    while let Some(job) = queue.blocking_recv() {
        if job.result.is_closed() || job.bridge.cancel.is_cancelled() {
            continue;
        }
        let result = match &entry {
            Err(error) => Err(anyhow!(
                "CPython initialization failed: {error}. Check meval==2.5 and restart."
            )),
            Ok(run) => Python::attach(|py| -> Result<(Evaluation, u8)> {
                let value = run
                    .bind(py)
                    .call1((
                        job.bridge,
                        job.source,
                        job.message,
                        job.reply,
                        job.modules,
                        job.action,
                        job.token,
                    ))
                    .map_err(|_| anyhow!("Python evaluation interrupted"))?;
                let ((source, result, stdout, error), events) = value.extract()?;
                Ok((
                    Evaluation {
                        source,
                        result,
                        stdout,
                        error,
                    },
                    events,
                ))
            }),
        };
        let _ = job.result.send(result);
    }
}

fn sender() -> Result<&'static mpsc::Sender<Job>> {
    static QUEUE: OnceLock<std::io::Result<mpsc::Sender<Job>>> = OnceLock::new();
    let path = std::env::var_os("ATARUSTIA_PYTHON")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            anyhow!("Python disabled. Set ATARUSTIA_PYTHON to the venv interpreter and restart.")
        })?;
    QUEUE
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel(8);
            std::thread::Builder::new()
                .name("atarustia-python".into())
                .spawn(move || worker(path.into(), rx))?;
            Ok(tx)
        })
        .as_ref()
        .map_err(|e| anyhow!("Python worker unavailable: {e}"))
}

async fn evaluate(
    ctx: &Context,
    source: &str,
    message: MessageData,
    reply: Option<MessageData>,
) -> Result<Evaluation> {
    ensure!(
        message.4 && message.2 == Some(ctx.owner),
        "Python requires the account owner"
    );
    let (output, _, _) = submit(ctx, "eval", 0, source, Some(message), reply, None).await?;
    let hide = ctx.db.get("Executor", "__config__")["hide_phone"] != false;
    let redact = |value| {
        ctx.logs
            .executor_text(crate::output::censor(value, &ctx.secrets), hide)
    };
    Ok(Evaluation {
        source: redact(output.source),
        result: output.result.map(redact),
        stdout: redact(output.stdout),
        error: output.error.map(redact),
    })
}

async fn submit(
    ctx: &Context,
    action: &'static str,
    token: u64,
    source: &str,
    message: Option<MessageData>,
    reply: Option<MessageData>,
    origin: Option<&Message>,
) -> Result<(Evaluation, u8, plugins::LibraryConfigs)> {
    let queue = sender()?;
    let cancel = if matches!(action, "unload" | "discard") {
        CancellationToken::new()
    } else {
        ctx.stop.child_token()
    };
    let _guard = cancel.clone().drop_guard();
    let modules = crate::help::catalog(ctx)
        .modules
        .into_iter()
        .map(|m| (m.name, m.commands.into_iter().map(|c| c.name).collect()))
        .collect();
    let (active_plugins, library_configs) = {
        let registry = ctx.modules.lock().unwrap();
        let plugins = registry.python.values();
        let configs = plugins
            .clone()
            .find(|p| p.token == token)
            .map(|p| p.libraries.clone())
            .unwrap_or_default();
        (plugins.map(|p| p.token).collect(), configs)
    };
    let (result, mut rx) = oneshot::channel();
    let (forms, mut requests) = mpsc::channel::<inline::Request>(1);
    let inline_ready = ctx.bot.read().await.is_some();
    queue
        .try_send(Job {
            bridge: Bridge {
                owner: ctx.owner,
                prefix: ctx.db.prefix(),
                language: ctx.db.language(),
                active_plugins,
                library_configs: library_configs.clone(),
                seen: ctx.seen.clone(),
                libraries: plugins::directory(ctx).join("libraries"),
                allow_library_fetch: action == "install",
                inline_ready,
                premium: ctx
                    .db
                    .get("RustRuntime", "premium")
                    .as_bool()
                    .unwrap_or(false),
                inline_handles: matches!(action, "command" | "callback" | "inline_query")
                    .then(|| ctx.forms.lock().unwrap().python_handles(token)),
                forms: origin.map(|_| forms),
                client: ctx.client.clone(),
                peer_cache: ctx.peer_cache.clone(),
                db: ctx.db.clone(),
                runtime: Handle::current(),
                cancel: cancel.clone(),
                background: (action == "activate_loops").then(|| ctx.stop.child_token()),
            },
            action,
            token,
            source: source.into(),
            message,
            reply,
            modules,
            result,
        })
        .map_err(|_| anyhow!("Python worker busy or unavailable"))?;
    let run = async {
        loop {
            tokio::select! {
                result = &mut rx => return result,
                Some((payload,response)) = requests.recv(), if origin.is_some() => {
                    let result = inline::deliver(ctx,origin.unwrap(),token,&payload).await;
                    let _ = response.send(result);
                }
            }
        }
    };
    let output = tokio::select! {
        _ = cancel.cancelled() => anyhow::bail!("Python evaluation cancelled"),
        received = tokio::time::timeout(Duration::from_secs(30), run) => received
            .map_err(|_| anyhow!("Python timeout; synchronous code may still be running"))???,
    };
    Ok((output.0, output.1, library_configs))
}

pub(crate) async fn command(
    ctx: &Context,
    m: &Message,
    args: &str,
    grep: Option<&Grep>,
) -> Result<Option<String>> {
    let current = snapshot(m);
    sender()?;
    let reply = if m.reply_to_message_id().is_some() {
        m.get_reply().await?
    } else {
        None
    };
    let started = Instant::now();
    let output = evaluate(ctx, args, current, reply.as_ref().map(snapshot)).await?;
    if grep.is_some() {
        return Ok(Some(output.body()));
    }
    crate::executor_output::python(ctx, m, output, started.elapsed()).await?;
    Ok(None)
}

impl Evaluation {
    pub fn body(&self) -> String {
        [
            self.error.as_deref().or(self.result.as_deref()),
            (!self.stdout.is_empty()).then_some(self.stdout.as_str()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Credentials, session::MasterKey, telegram::Connection};
    use std::sync::Mutex;

    #[tokio::test]
    async fn python_command_uses_the_active_account() {
        let root = tempfile::tempdir().unwrap();
        let key = Arc::new(MasterKey::load(root.path()).unwrap());
        let credentials = Credentials {
            api_id: 123,
            api_hash: "0".repeat(32),
        };
        let connection = Connection::temporary(&credentials, key, None).unwrap();
        let ctx = Context {
            #[cfg(feature = "python")]
            peer_cache: connection.handle.session.clone(),
            client: connection.client.clone(),
            db: Arc::new(crate::database::Database::open(root.path(), 1).unwrap()),
            modules: Mutex::new(crate::modules::Registry::load(root.path(), 1).unwrap()),
            owner: 1,
            username: Some("owner".into()),
            root: root.path().into(),
            start: Instant::now(),
            allow_shell: false,
            stop: Default::default(),
            web: None,
            secrets: vec![],
            rate: Default::default(),
            semaphore: Arc::new(tokio::sync::Semaphore::new(32)),
            seen: Default::default(),
            logs: Default::default(),
            access: Default::default(),
            events: Default::default(),
            maintenance: Default::default(),
            account: "test".into(),
            forms: Default::default(),
            bot: Default::default(),
            jobs: Default::default(),
            api_limits: Default::default(),
            native: Default::default(),
            accounts: Default::default(),
        };

        // Original layer 230 Message fixtures round-tripped through the Rust codec.
        let wire = |raw: &str| {
            use grammers_client::tl::{self, Deserializable};
            tl::enums::Message::from_bytes(&hex::decode(raw).unwrap())
                .unwrap()
                .to_bytes()
        };
        let message = (
            7,
            1,
            Some(1),
            "!e".to_string(),
            true,
            Some(6),
            wire(
                "d3b900760a010000000000000700000022175159010000000000000022175159010000000000000066dd971b10000000060000000000000002216500",
            ),
        );
        let reply = (
            6,
            1,
            Some(1),
            "sum(range(10))".to_string(),
            true,
            None,
            wire(
                "d3b90076020100000000000006000000221751590100000000000000221751590100000000000000000000000e73756d2872616e6765283130292900",
            ),
        );
        let mut denied = message.clone();
        denied.2 = Some(2);
        assert!(evaluate(&ctx, "1", denied, None).await.is_err());
        let mut incoming = message.clone();
        incoming.4 = false;
        assert!(evaluate(&ctx, "1", incoming, None).await.is_err());
        ctx.db.set("example", "key", 42).unwrap();
        ctx.logs.add_secret("synthetic-secret".into());
        let run =
            |source: &'static str| evaluate(&ctx, source, message.clone(), Some(reply.clone()));
        let value = run("").await.unwrap();
        assert_eq!(value.result.as_deref(), Some("45"), "{:?}", value.error);
        assert_eq!(value.source, "sum(range(10))");
        let value = run(r#"import asyncio
await asyncio.sleep(0)
print(m.id, r.id, chat.user_id)
assert (await event.get_reply_message()) is reply
assert client is c is m.client
assert 'e' in lookup('Executor').commands
assert self.tg_id == 1
db.get('example', 'key')"#)
        .await
        .unwrap();
        assert_eq!(value.result.as_deref(), Some("42"), "{:?}", value.error);
        assert_eq!(value.stdout, "7 6 1\n");
        if PathBuf::from(std::env::var_os("ATARUSTIA_PYTHON").unwrap())
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("atarustia-tl")
            .is_dir()
        {
            plugins::test_lifecycle(&ctx, message.clone()).await;
            let value = run(r#"from telethon.tl.types import Message as Imported
from herokutl.tl.functions.updates import GetStateRequest as State
assert isinstance(m, Imported) and isinstance(r, Message)
assert Imported is ataraxiatl.types.Message
assert (await client.get_input_entity('me')).__class__ is InputPeerSelf
assert isinstance(State(), TLRequest)
assert await c.get_peer_id(m.peer_id) == 1
try:
    await c(telethon.functions.help.GetConfigRequest())
except NotImplementedError:
    ok = True
else:
    ok = False
ok"#)
            .await
            .unwrap();
            assert_eq!(value.result.as_deref(), Some("True"), "{:?}", value.error);
        }
        let failed = run("print('synthetic-secret')\nraise ValueError('synthetic-secret')")
            .await
            .unwrap();
        assert!(
            failed
                .error
                .as_ref()
                .unwrap()
                .contains("ValueError: <redacted>")
        );
        assert!(!failed.source.contains("synthetic-secret"));
        assert_eq!(failed.stdout, "<redacted>\n");
        assert!(
            run("if")
                .await
                .unwrap()
                .error
                .unwrap()
                .contains("SyntaxError")
        );
        let (a, b) = tokio::join!(run("print('one')"), run("print('two')"));
        assert_eq!(a.unwrap().stdout, "one\n");
        assert_eq!(b.unwrap().stdout, "two\n");
        assert!(
            tokio::time::timeout(
                Duration::from_millis(150),
                run("import asyncio\nawait asyncio.sleep(60)")
            )
            .await
            .is_err()
        );
        let value = tokio::time::timeout(Duration::from_secs(3), run("1+2"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(value.result.as_deref(), Some("3"));
        connection.close().await.unwrap();
    }
}
