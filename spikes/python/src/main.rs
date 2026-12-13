//! Single-use embedding probe. Never accepts module source or Telegram credentials.
#[path = "../../../src/python/initialize.rs"]
mod initialize;
use pyo3::{exceptions::PyRuntimeError, ffi, prelude::*, types::PyModule};
use std::{
    env,
    ffi::CString,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    runtime::{Builder, Handle},
    sync::Semaphore,
    task::AbortHandle,
};

const CAPACITY: usize = 32;

#[pyclass(frozen)]
struct Ticket(AbortHandle);

#[pymethods]
impl Ticket {
    fn cancel(&self) {
        self.0.abort();
    }
}

#[pyclass(frozen)]
struct Invocation {
    account: u64,
    module: String,
    invocation: u64,
    runtime: Handle,
    slots: Arc<Semaphore>,
}

#[pymethods]
impl Invocation {
    fn submit(
        &self,
        sequence: u64,
        delay_ms: u64,
        event_loop: Py<PyAny>,
        complete: Py<PyAny>,
    ) -> PyResult<Ticket> {
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| PyRuntimeError::new_err("bridge queue full"))?;
        let identity = (self.account, self.module.clone(), self.invocation);
        let task = self.runtime.spawn(async move {
            if delay_ms != 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            // Only the blocking pool may wait for the GIL. The loop owns its Futures.
            tokio::task::spawn_blocking(move || {
                Python::attach(|py| {
                    let result = sequence.checked_mul(2);
                    if let Err(error) = event_loop.call_method1(
                        py,
                        "call_soon_threadsafe",
                        (complete, identity, result),
                    ) {
                        error.print(py);
                    }
                });
                drop(permit);
            })
            .await
            .expect("Python completion panicked");
        });
        Ok(Ticket(task.abort_handle()))
    }

    fn available(&self) -> usize {
        self.slots.available_permits()
    }
}

fn probe(py: Python<'_>, runtime: &Handle, root: PathBuf) -> PyResult<()> {
    let evaluator = CString::new(include_str!("../../../src/python/evaluator.py")).unwrap();
    PyModule::from_code(py, &evaluator, c"evaluator.py", c"bridge_eval")?;
    let source = CString::new(include_str!("../probe.py")).unwrap();
    let module = PyModule::from_code(py, &source, c"probe.py", c"bridge_probe")?;
    let slots = Arc::new(Semaphore::new(CAPACITY));
    let context = |account, name: &str, invocation| Invocation {
        account,
        module: name.into(),
        invocation,
        runtime: runtime.clone(),
        slots: slots.clone(),
    };
    let evaluation = module.getattr("run")?.call1((
        root,
        context(1, "alpha", 101),
        context(2, "beta", 202),
        CAPACITY,
    ))?;
    let (_, value, output, error): (String, Option<String>, String, Option<String>) =
        evaluation.extract()?;
    if error.is_some() || output != "ok\n" || value.as_deref() != Some("((1, 'alpha', 101), 42)") {
        return Err(PyRuntimeError::new_err(
            "unexpected Python evaluation result",
        ));
    }
    if slots.available_permits() != CAPACITY {
        return Err(PyRuntimeError::new_err("outstanding bridge requests"));
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    let executable =
        PathBuf::from(env::var_os("PYO3_PYTHON").ok_or("set PYO3_PYTHON to the venv interpreter")?);
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()?;
    // SAFETY: single-use executable, before starting any interpreter work.
    let (root, main_thread) = unsafe { initialize::initialize(&executable)? };
    let ready = start.elapsed();
    let passed = Python::attach(|py| match probe(py, runtime.handle(), root) {
        Ok(()) => true,
        Err(error) => {
            error.print(py);
            false
        }
    });
    let stop = Instant::now();
    // Drain the runtime without the GIL before destroying the interpreter.
    drop(runtime);
    // SAFETY: no running tasks or Rust-owned Python references remain. No reinitialization.
    let status = unsafe {
        ffi::PyEval_RestoreThread(main_thread);
        ffi::Py_FinalizeEx()
    };
    if !passed || status != 0 {
        return Err("embedding probe failed".into());
    }
    println!(
        "init_us={} shutdown_us={}",
        ready.as_micros(),
        stop.elapsed().as_micros()
    );
    Ok(())
}
