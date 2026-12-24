//! Connects forms and functions to the server, if this build has them.

use std::collections::BTreeMap;
use std::path::PathBuf;

use hotfoil_server::DynamicRoute;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(feature = "forms"), allow(dead_code))]
pub(crate) struct Form {
    pub(crate) path: String,
    pub(crate) then: String,
    pub(crate) database: PathBuf,
    #[serde(default)]
    required: Vec<String>,
    trap: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(feature = "functions"), allow(dead_code))]
pub(crate) struct Function {
    pub(crate) path: String,
    pub(crate) module: PathBuf,
    #[serde(default = "one_second")]
    timeout_ms: u32,
    #[serde(default = "enough_memory")]
    memory_mb: u16,
    #[serde(default = "one_megabyte")]
    pub(crate) max_body_kb: u32,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

fn one_second() -> u32 {
    1000
}

fn enough_memory() -> u16 {
    64
}

fn one_megabyte() -> u32 {
    1024
}

/// Opens databases and compiles modules.
pub(crate) fn routes(forms: &[Form], functions: &[Function]) -> Result<Vec<DynamicRoute>, String> {
    let mut routes = form_routes(forms)?;
    routes.extend(function_routes(functions)?);
    Ok(routes)
}

/// More than any form without files needs.
#[cfg(feature = "forms")]
const MAX_FORM_BYTES: usize = 64 * 1024;

#[cfg(feature = "forms")]
fn form_routes(forms: &[Form]) -> Result<Vec<DynamicRoute>, String> {
    use hotfoil_dynamic::{Database, FormConfig};

    let mut databases: BTreeMap<&PathBuf, Database> = BTreeMap::new();
    let mut routes = Vec::new();
    for form in forms {
        let database = match databases.get(&form.database) {
            Some(database) => database,
            None => {
                let opened = Database::open(&form.database).map_err(|error| {
                    format!("error: cannot use {}: {error}", form.database.display())
                })?;
                databases.entry(&form.database).or_insert(opened)
            }
        };
        let config = FormConfig {
            path: form.path.clone(),
            then: form.then.clone(),
            required: form.required.clone(),
            trap: form.trap.clone(),
        };
        routes.push(DynamicRoute {
            path: form.path.clone(),
            max_body: MAX_FORM_BYTES,
            answer: database.form(config),
        });
    }
    Ok(routes)
}

#[cfg(not(feature = "forms"))]
fn form_routes(forms: &[Form]) -> Result<Vec<DynamicRoute>, String> {
    if forms.is_empty() {
        return Ok(Vec::new());
    }
    Err("error: this hotfoil was built without forms; build it with `--features forms`".into())
}

#[cfg(feature = "functions")]
fn function_routes(functions: &[Function]) -> Result<Vec<DynamicRoute>, String> {
    use std::time::Duration;

    use hotfoil_dynamic::{FunctionConfig, Runtime};

    if functions.is_empty() {
        return Ok(Vec::new());
    }
    let runtime = Runtime::new().map_err(|error| format!("error: {error}"))?;
    let mut routes = Vec::new();
    for function in functions {
        let config = FunctionConfig {
            timeout: Duration::from_millis(function.timeout_ms.into()),
            memory: usize::from(function.memory_mb) * 1024 * 1024,
            env: function.env.clone(),
        };
        let answer = runtime
            .function(&function.module, config)
            .map_err(|error| format!("error: cannot use {}: {error}", function.module.display()))?;
        routes.push(DynamicRoute {
            path: function.path.clone(),
            max_body: function.max_body_kb as usize * 1024,
            answer,
        });
    }
    Ok(routes)
}

#[cfg(not(feature = "functions"))]
fn function_routes(functions: &[Function]) -> Result<Vec<DynamicRoute>, String> {
    if functions.is_empty() {
        return Ok(Vec::new());
    }
    Err(
        "error: this hotfoil was built without functions; build it with `--features functions`"
            .into(),
    )
}

/// Prints what visitors sent, as a JSON object on each line.
#[cfg(feature = "forms")]
pub(crate) fn submissions(database: &std::path::Path) -> Result<(), String> {
    let name = database.display();
    if !database.is_file() {
        return Err(format!("error: there is no {name}"));
    }
    let database = hotfoil_dynamic::Database::open(database)
        .map_err(|error| format!("error: cannot use {name}: {error}"))?;
    match database.export(&mut std::io::stdout().lock()) {
        // Someone looks only at the first lines, for example with `head`.
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        result => result.map_err(|error| format!("error: {error}")),
    }
}
