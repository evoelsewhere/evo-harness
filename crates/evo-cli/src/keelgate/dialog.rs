//! Questions of the engine: there is nobody to put them to.

use serde_json::{json, Value};

/// The answer that takes a question back.
pub fn refuse(request: &Value) -> Value {
    json!({
        "type": "ui_dialog_response",
        "requestId": request["requestId"],
        "cancelled": true,
    })
}
