//! Replace the match arms with messages to the host's GUI thread.
use mage_core::{Event, HostTool, Mage};
use serde_json::json;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let tool = HostTool::new(
        "canvas_size",
        "Read the canvas dimensions in pixels",
        json!({"type":"object","properties":{},"additionalProperties":false}),
        |args| async move {
            anyhow::ensure!(args == json!({}), "No arguments expected.");
            Ok("800 x 600".into())
        },
    );
    let mut builder = Mage::builder()
        .workspace(".")
        .base_url(std::env::var("MODEL_URL")?)
        .model(std::env::var("MODEL_NAME")?)
        .register_tool(tool);
    if let Ok(key) = std::env::var("MODEL_API_KEY") {
        builder = builder.api_key(key);
    }
    let mage = builder.build()?;
    let mut session = mage.new_session();
    let prompt = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "What size is my canvas?".into());
    let mut turn = session.send(prompt)?;
    while let Some(event) = turn.recv().await {
        match event {
            Event::Text(delta) => print!("{delta}"),
            Event::Approval(request) => {
                // Only the constant, read-only demo callback may run unattended.
                let allow = request.tool() == "canvas_size" && request.input() == &json!({});
                request.respond(allow);
            }
            Event::Error(message) => anyhow::bail!(message),
            Event::Done { interrupted } => {
                anyhow::ensure!(!interrupted, "Cancelled.");
                println!();
            }
            _ => {}
        }
    }
    Ok(())
}
