//! The sandboxed Lua engine and the parser script loader.
//!
//! One Lua state is built per process and shared by the registry. Each call
//! loads the script into a fresh environment, so state cannot leak from one
//! document to the next or between parsers.
//!
//! The sandbox is deliberately small: no filesystem, network, clock, dynamic
//! code loading, or imports, and hard limits on instructions, memory, and wall
//! time.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mlua::{
    Error, Function, HookTriggers, IntoLuaMulti, Lua, LuaOptions, StdLib, Table, Value, Variadic,
    VmState,
};

use crate::spec::{InputKind, Meta};

/// The only file a parser directory may contain besides `fixtures/`.
pub const SCRIPT_FILE: &str = "parser.lua";

/// Maximum script operations per document before the parser is aborted.
const MAX_OPERATIONS: u64 = 10_000_000;
/// How many Lua instructions pass between hook checks.
const INSTRUCTION_STRIDE: u32 = 10_000;
/// Wall-clock ceiling per document.
const MAX_SECONDS: u64 = 10;
/// Memory ceiling for the corpus state.
const MAX_MEMORY: usize = 64 * 1024 * 1024;

const OPERATION_LIMIT: &str = "parser exceeded its operation limit";
const TIME_LIMIT: &str = "parser exceeded its time limit";

/// The sandboxed Lua state and its per-call deadline.
pub struct Executor {
    globals: Table,
    lua: Lua,
    deadline: Arc<Mutex<Instant>>,
    instructions: Arc<AtomicU64>,
}

impl Default for Executor {
    fn default() -> Self {
        Self::new()
    }
}

impl Executor {
    pub fn new() -> Self {
        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8,
            LuaOptions::default(),
        )
        .expect("create the Lua parser state");

        let globals = lua.globals();

        // The base library is always loaded. Remove everything that can load
        // code, read files, or inspect the runtime, and keep stdout clean.
        for name in [
            "load",
            "loadfile",
            "dofile",
            "require",
            "collectgarbage",
            "warn",
            "setmetatable",
            "getmetatable",
        ] {
            globals
                .set(name, Value::Nil)
                .unwrap_or_else(|error| panic!("remove Lua global `{name}`: {error}"));
        }
        globals
            .set(
                "print",
                lua.create_function(|_, _: Variadic<Value>| Ok(()))
                    .expect("create the Lua print stub"),
            )
            .expect("install the Lua print stub");

        lua.set_memory_limit(MAX_MEMORY)
            .expect("set the Lua memory limit");
        lua.set_warning_function(|_, _, _| Ok(()));

        crate::mail::register(&lua, &globals).expect("register mail host functions");
        crate::statement::register(&lua, &globals).expect("register statement host functions");

        let deadline = Arc::new(Mutex::new(Instant::now()));
        let instructions = Arc::new(AtomicU64::new(0));

        let watch_deadline = Arc::clone(&deadline);
        let watch_instructions = Arc::clone(&instructions);
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(INSTRUCTION_STRIDE),
            move |_lua, _debug| {
                let used =
                    watch_instructions.fetch_add(u64::from(INSTRUCTION_STRIDE), Ordering::Relaxed);
                if used >= MAX_OPERATIONS {
                    return Err(Error::runtime(OPERATION_LIMIT));
                }

                let expired = watch_deadline
                    .lock()
                    .map(|deadline| Instant::now() > *deadline)
                    .unwrap_or(true);
                if expired {
                    return Err(Error::runtime(TIME_LIMIT));
                }

                Ok(VmState::Continue)
            },
        )
        .expect("install the Lua parser hook");

        Self {
            globals,
            lua,
            deadline,
            instructions,
        }
    }

    /// The Lua state, used by the hosts to build userdata and convert values.
    pub(crate) fn lua(&self) -> &Lua {
        &self.lua
    }

    fn arm(&self) {
        if let Ok(mut deadline) = self.deadline.lock() {
            *deadline = Instant::now() + Duration::from_secs(MAX_SECONDS);
        }
        self.instructions.store(0, Ordering::Relaxed);
    }

    /// Build a fresh script environment with isolated copies of the standard
    /// library tables and read-only access to the host helpers.
    fn fresh_env(&self) -> mlua::Result<Table> {
        let env = self.lua.create_table()?;
        let metatable = self.lua.create_table()?;
        metatable.set("__index", self.globals.clone())?;
        env.set_metatable(Some(metatable))?;
        env.set("_G", env.clone())?;

        for name in ["string", "table", "math", "utf8"] {
            if let Some(library) = self.globals.get::<Option<Table>>(name)? {
                env.set(name, copy_table(&self.lua, &library)?)?;
            }
        }

        Ok(env)
    }

    /// Execute a script in a fresh environment and return that environment.
    fn run(&self, path: &Path, source: &str) -> mlua::Result<Table> {
        let env = self.fresh_env()?;
        self.lua
            .load(source)
            .set_name(path.display().to_string())
            .set_environment(env.clone())
            .exec()?;
        Ok(env)
    }

    /// Call a script function with a fresh environment and a fresh deadline.
    pub fn call(
        &self,
        script: &Script,
        name: &str,
        args: impl IntoLuaMulti,
    ) -> Result<Value, Error> {
        self.arm();
        let env = self.run(&script.source_file, &script.source)?;
        let function: Function = env.get(name)?;
        function.call(args)
    }

    /// Evaluate a snippet in the host state. Only for tests and tooling.
    pub fn eval(&self, source: &str) -> Result<Value, Error> {
        self.arm();
        let env = self.fresh_env()?;
        self.lua
            .load(source)
            .set_name("eval")
            .set_environment(env)
            .eval()
    }
}

fn copy_table(lua: &Lua, source: &Table) -> mlua::Result<Table> {
    let copy = lua.create_table()?;
    for pair in source.pairs::<Value, Value>() {
        let (key, value) = pair?;
        copy.set(key, value)?;
    }
    Ok(copy)
}

/// Build the engine every parser runs in.
pub fn engine() -> Executor {
    Executor::new()
}

/// A loaded `parser.lua`.
#[derive(Debug)]
pub struct Script {
    pub id: String,
    pub meta: Meta,
    pub source_file: PathBuf,
    pub(crate) source: String,
}

impl Script {
    /// Load a script and read its `meta()`.
    pub fn load(executor: &Executor, path: &Path, id: String) -> Result<Self, String> {
        let source = std::fs::read_to_string(path)
            .map_err(|error| format!("{}: {error}", path.display()))?;

        executor.arm();
        let env = executor
            .run(path, &source)
            .map_err(|error| describe_parse_error(path, &error))?;

        let meta = match env
            .get::<Value>("meta")
            .map_err(|error| describe_parse_error(path, &error))?
        {
            Value::Function(function) => function,
            Value::Nil => return Err("every parser must define `function meta()`".to_owned()),
            _ => return Err("`meta` must be a function".to_owned()),
        };

        let mail = entry_function(&env, "parse_mail")
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let statement = entry_function(&env, "parse_statement")
            .map_err(|error| format!("{}: {error}", path.display()))?;

        let input = match (mail, statement) {
            (true, false) => InputKind::Mail,
            (false, true) => InputKind::Statement,
            (false, false) => {
                return Err(
                    "a parser must define `function parse_mail(ctx)` or `function parse_statement(doc)`"
                        .to_owned(),
                )
            }
            (true, true) => {
                return Err(
                    "a parser may define `parse_mail` or `parse_statement`, not both".to_owned(),
                )
            }
        };

        let value = meta
            .call::<Value>(())
            .map_err(|error| describe_runtime_error("meta()", &error))?;
        let meta = Meta::from_lua(executor.lua(), value, input, &id)?;

        Ok(Self {
            id,
            meta,
            source_file: path.to_path_buf(),
            source,
        })
    }

    pub fn input(&self) -> InputKind {
        self.meta.input
    }

    pub fn summary(&self) -> crate::spec::SpecSummary {
        crate::spec::SpecSummary {
            id: self.id.clone(),
            version: self.meta.version,
            bank: self.meta.bank.clone(),
            kind: self.meta.kind,
            input: self.meta.input.as_str(),
            file: self.source_file.clone(),
        }
    }
}

fn entry_function(env: &Table, name: &str) -> Result<bool, String> {
    match env.get::<Value>(name).map_err(|error| error.to_string())? {
        Value::Nil => Ok(false),
        Value::Function(_) => Ok(true),
        _ => Err(format!("`{name}` must be a function")),
    }
}

/// The directory a parser's fixtures live in.
pub fn fixtures_dir(script: &Script) -> PathBuf {
    script
        .source_file
        .parent()
        .map(|dir| dir.join("fixtures"))
        .unwrap_or_default()
}

fn describe_parse_error(path: &Path, error: &Error) -> String {
    format!("{}: {}", path.display(), error)
}

pub(crate) fn describe_runtime_error(entry: &str, error: &Error) -> String {
    match root_cause(error) {
        Error::RuntimeError(message) if message == OPERATION_LIMIT => {
            format!("{entry}: {OPERATION_LIMIT}")
        }
        Error::RuntimeError(message) if message == TIME_LIMIT => {
            format!("{entry}: {TIME_LIMIT}")
        }
        Error::MemoryError(_) => {
            format!("{entry}: parser exceeded its memory limit")
        }
        other => format!("{entry}: {other}"),
    }
}

fn root_cause(error: &Error) -> &Error {
    match error {
        Error::CallbackError { cause, .. } => root_cause(cause),
        Error::WithContext { cause, .. } => root_cause(cause),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::LuaSerdeExt;

    #[test]
    fn an_empty_table_deserializes_as_an_empty_sequence() {
        let executor = Executor::new();
        let value = executor.eval("return {}").unwrap();
        let values: Vec<String> = executor.lua().from_value(value).unwrap();
        assert!(values.is_empty());
    }

    #[test]
    fn sandbox_exposes_no_io() {
        let executor = Executor::new();
        for name in [
            "io",
            "os",
            "package",
            "debug",
            "coroutine",
            "require",
            "load",
            "dofile",
            "setmetatable",
        ] {
            assert!(
                matches!(
                    executor.eval(&format!("return {name}")).unwrap(),
                    Value::Nil
                ),
                "`{name}` must be absent"
            );
        }
        assert!(executor.eval("os.execute('ls')").is_err());
        assert!(executor.eval("require('x')").is_err());
        assert!(executor.eval("load('return 1')").is_err());
    }

    #[test]
    fn runaway_loops_are_stopped() {
        let executor = Executor::new();
        let error = executor.eval("while true do end").unwrap_err();
        let message = describe_runtime_error("eval", &error);
        assert!(
            message.contains("operation limit") || message.contains("time limit"),
            "{message}"
        );
    }

    #[test]
    fn meta_and_entry_points_are_required() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("parser.lua");
        std::fs::write(
            &path,
            r#"
function meta()
  return { bank = "test", kind = "purchase", labels = { "A" } }
end
function parse_mail(ctx)
  return { amount = 1, occurred_at = "2026-01-01" }
end
"#,
        )
        .unwrap();

        let script = Script::load(&Executor::new(), &path, "test".to_owned()).unwrap();
        assert_eq!(script.input(), InputKind::Mail);
    }

    #[test]
    fn state_does_not_leak_between_calls() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("parser.lua");
        std::fs::write(
            &path,
            r#"
function meta()
  return { bank = "test", kind = "purchase", labels = { "A" } }
end

function parse_mail(ctx)
  counter = (counter or 0) + 1
  if counter ~= 1 then
    error("state leaked between calls")
  end
  return { amount = 1, occurred_at = "2026-01-01" }
end
"#,
        )
        .unwrap();

        let executor = Executor::new();
        let script = Script::load(&executor, &path, "test".to_owned()).unwrap();
        let ctx = executor.lua().create_table().unwrap();
        for _ in 0..2 {
            executor
                .call(&script, "parse_mail", ctx.clone())
                .expect("fresh environment");
        }
    }
}
