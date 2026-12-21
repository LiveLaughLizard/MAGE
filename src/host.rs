//! Per-instance tools for applications embedding the turn loop.

use crate::providers::ToolSpec;
use crate::tools::ToolContext;
use anyhow::{Result, ensure};
use serde_json::Value;
use std::pin::Pin;
use std::sync::Arc;

type Response = Pin<Box<dyn Future<Output = Result<String>> + Send>>;

/// An asynchronous function exposed to the model by the embedding application.
/// The schema describes the input to the model. The handler must validate it.
#[derive(Clone)]
pub struct HostTool {
    spec: ToolSpec,
    handler: Arc<dyn Fn(Value) -> Response + Send + Sync>,
}

impl HostTool {
    /// Create a tool. Each invocation requires a new approval from the host.
    pub fn new<F, Fut>(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
        handler: F,
    ) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<String>> + Send + 'static,
    {
        Self {
            spec: ToolSpec {
                name: name.into(),
                description: description.into(),
                schema: input_schema,
            },
            handler: Arc::new(move |input| Box::pin(handler(input))),
        }
    }
}

pub(crate) struct HostTools(Vec<HostTool>);

pub(crate) const BUILTINS: &[&str] = &["read", "glob", "grep", "list"];

pub(crate) fn builtin(ctx: &ToolContext, name: &str) -> bool {
    BUILTINS.contains(&name) && ctx.allow.iter().flatten().any(|s| s == name)
}

impl HostTools {
    pub(crate) fn new(tools: Vec<HostTool>) -> Result<Self> {
        let mut names = std::collections::HashSet::new();
        for tool in &tools {
            let name = tool.spec.name.as_str();
            ensure!(
                (1..=64).contains(&name.len())
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
                "Invalid tool name: {name}"
            );
            ensure!(!BUILTINS.contains(&name), "Reserved tool name: {name}");
            ensure!(names.insert(name), "Duplicate tool name: {name}");
            ensure!(tool.spec.schema.is_object(), "Invalid schema for {name}");
        }
        Ok(Self(tools))
    }

    pub(crate) fn specs(&self) -> impl Iterator<Item = ToolSpec> + '_ {
        self.0.iter().map(|tool| tool.spec.clone())
    }

    pub(crate) fn get(&self, name: &str) -> Option<&HostTool> {
        self.0.iter().find(|tool| tool.spec.name == name)
    }
}

impl HostTool {
    pub(crate) async fn call(&self, input: Value) -> Result<String> {
        (self.handler)(input).await
    }
}
