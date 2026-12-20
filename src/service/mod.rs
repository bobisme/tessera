//! Sequential JSON-RPC 2.0 over LSP stdio framing. Only generated proof
//! requests reach Lean. Package-aware LSP operations resolve open file URIs
//! through the offline module loader.
mod edits;
mod engine;
mod lsp;

use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    process::ExitCode,
};

const MAX_FRAME: usize = 4 * 1024 * 1024;
type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
struct Error {
    code: i32,
    message: String,
    failure: Option<Box<tessera::ExecutionFailure>>,
}
impl Error {
    fn new(code: i32, message: String) -> Self {
        Self {
            code,
            message,
            failure: None,
        }
    }
    fn execution(code: i32, failure: tessera::ExecutionFailure) -> Self {
        Self {
            code,
            message: failure.to_string(),
            failure: Some(Box::new(failure)),
        }
    }
    fn params(s: &str) -> Self {
        Self::new(-32602, s.into())
    }
    fn method(s: &str) -> Self {
        Self::new(-32601, format!("unknown method: {s}"))
    }
    fn reply(self, id: &Value) -> Value {
        let mut error = json!({"code":self.code,"message":self.message});
        if let Some(failure) = self.failure {
            error["data"] = json!(failure);
        }
        json!({"jsonrpc":"2.0","id":id,"error":error})
    }
}
impl From<String> for Error {
    fn from(s: String) -> Self {
        Self::new(-32000, s)
    }
}
fn number(v: &Value, key: &str) -> Result<u64> {
    v[key]
        .as_u64()
        .ok_or_else(|| Error::params(&format!("expected unsigned integer {key}")))
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .ok_or_else(|| Error::params(&format!("expected string {key}")))
}

fn determination(
    def: &tessera::modules::Definition,
    selection: &str,
    params: &Value,
    project: impl FnOnce() -> std::result::Result<tessera::modules::Project, String>,
) -> Result<Value> {
    let input = params
        .get("input")
        .map(|value| {
            serde_json::from_value::<Vec<i64>>(value.clone())
                .map_err(|_| Error::params("expected i64 input array"))
        })
        .transpose()?;
    let mut claims = def.determination_claims(selection, input.as_deref())?;
    def.check_specification_implementation(&mut claims, project);
    serde_json::to_value(claims).map_err(|err| Error::new(-32603, err.to_string()))
}

fn read_frame(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid JSON-RPC framing");
    let mut length = None;
    let mut remaining = 8192;
    loop {
        let mut line = String::new();
        let n = input.by_ref().take(remaining).read_line(&mut line)?;
        if n == 0 && remaining == 8192 {
            return Ok(None);
        }
        if !line.ends_with('\n') {
            return Err(invalid());
        }
        remaining -= n as u64;
        if line.trim().is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').ok_or_else(invalid)?;
        if name.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() {
                return Err(invalid());
            }
            length = Some(value.trim().parse::<usize>().map_err(|_| invalid())?);
        }
    }
    let mut body = vec![0; length.filter(|n| *n <= MAX_FRAME).ok_or_else(invalid)?];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

fn send(output: &mut impl Write, msg: &Value) -> io::Result<()> {
    let data = serde_json::to_vec(msg)?;
    write!(output, "Content-Length: {}\r\n\r\n", data.len())?;
    output.write_all(&data)?;
    output.flush()
}

fn dispatch(server: &mut lsp::Server, msg: Value, events: &mut Vec<Value>) -> Option<Value> {
    let id = &msg["id"];
    let invalid = || Error::new(-32600, "invalid JSON-RPC request".into()).reply(&Value::Null);
    let Some(method) = msg["method"].as_str() else {
        return Some(invalid());
    };
    if msg["jsonrpc"] != "2.0" || !(id.is_null() || id.is_string() || id.is_number()) {
        return Some(invalid());
    }
    let notification = msg.get("id").is_none();
    let params = &msg["params"];
    let result = if !(params.is_null() || params.is_object()) {
        Err(Error::params("expected named parameters"))
    } else {
        server.handle(method, params.clone(), notification, events)
    };
    if notification {
        if let Err(e) = result
            && e.code != -32601
        {
            eprintln!("{method}: {}", e.message);
        }
        return None;
    }
    Some(match result {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(err) => err.reply(id),
    })
}

pub fn serve(lsp: bool, observe: bool) -> io::Result<ExitCode> {
    use tessera::observe::{CapturePolicy, Grant};
    let policy = if observe {
        CapturePolicy::new(
            Grant::Metadata,
            Grant::Metadata,
            Grant::Metadata,
            Grant::Metadata,
        )
    } else {
        CapturePolicy::default()
    };
    let mut server = lsp::Server::new(lsp, policy);
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    while let Some(data) = read_frame(&mut input)? {
        let mut events = vec![];
        let reply = match serde_json::from_slice(&data) {
            Err(_) => Some(Error::new(-32700, "parse error".into()).reply(&Value::Null)),
            Ok(Value::Array(batch)) if !lsp && !batch.is_empty() => {
                let mut replies = vec![];
                for item in batch {
                    if let Some(v) = dispatch(&mut server, item, &mut events) {
                        replies.push(v);
                    }
                    if server.exit.is_some() {
                        break;
                    }
                }
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            Ok(msg) => dispatch(&mut server, msg, &mut events),
        };
        if let Some(reply) = reply {
            send(&mut output, &reply)?;
        }
        for event in events {
            send(&mut output, &event)?;
        }
        if let Some(code) = server.exit {
            return Ok(code);
        }
    }
    Ok(ExitCode::SUCCESS)
}
