//! Compact tool help for managed providers. Preserve tool selection, dynamic catalogs and schema
//! constraints. Only remove field help covered by the summary or field names.

use crate::providers::ToolSpec;

pub(crate) fn descriptions(specs: &mut [ToolSpec]) {
    for spec in specs {
        let summary = match spec.name.as_str() {
            "bash" => {
                "Run bash; give a short description. Timeout 120s (max 600). Combined output capped at 30k chars. Background returns shell_id."
            }
            "bash_output" => {
                "Read new output and status by shell_id. Filter is regex. Use wait_seconds=30 instead of polling."
            }
            "kill_shell" => "Stop a background shell and its children.",
            "read" => {
                "Read files or list directories. Lines start at offset 1, limit 2000. PDF pages like 1-3,5. Supports images, notebooks and DOCX."
            }
            "write" => "Create or overwrite a whole file, making parent directories.",
            "edit" => "Replace exact text. old_string must be unique unless replace_all.",
            "glob" => "Find paths by glob (e.g. **/*.rs), newest first. Respects gitignore.",
            "grep" => {
                "Search file contents by Rust regex. include is a file glob. Returns path:line:text; respects gitignore."
            }
            "list" => "List two directory levels, respecting gitignore.",
            "webfetch" => "Fetch a URL as text.",
            "websearch" => "Search the web for links and snippets. Default 8 results, max 20.",
            "todowrite" => "Replace the session todo list. Keep one item in_progress.",
            "git_status" => "Show branch, upstream and changed files.",
            "git_diff" => {
                "Show unstaged changes by default, staged changes or changes against ref. stat summarizes."
            }
            "git_log" => "Recent commits, optionally by path or from ref.",
            "git_show" => "Show a commit and patch (default HEAD).",
            "git_commit" => {
                "Commit staged changes with user approval. all also includes unstaged tracked changes."
            }
            "symbols" => "Outline a source file with line ranges.",
            "find_symbol" => "Locate named definitions across the project.",
            "read_symbol" => {
                "Read a definition with line numbers. Supply path for ambiguous names."
            }
            "remember" => {
                "Store a brief durable project fact, not code, procedures or secrets. id updates a fact. Prefer user_profile for global preferences."
            }
            "recall" => "Search saved project memories.",
            "forget" => "Delete a superseded memory by id.",
            "user_profile" => {
                "Keep brief user-stated facts or preferences across projects, not guesses, one-off requests or project details. No duplicates or secrets. Match old for replace/remove. Atomic."
            }
            "question" => {
                "Ask 1–5 necessary user decisions, with 2–4 options each. Free text allowed. Don't ask what tools can answer."
            }
            "execute" => {
                "Run JavaScript to batch tools. tools.name({args}) returns text synchronously or throws. Use JSON.parse when needed. Return or print results. No direct I/O."
            }
            "schedule" => {
                "Only on request, schedule a standalone prompt here while MAGE is open. Requires approval. when: in 2h, daily at 09:00, or cron."
            }
            "kanban" => {
                "Manage shared boards. list/add need board; move/add need column; read/move/comment/update need card. Use body for comments."
            }
            "generate_image" => {
                "Generate an image and return its path. Costs money; requires approval. Specify composition/style. size WIDTHxHEIGHT, count 1–4."
            }
            "generate_video" => {
                "Generate a paid video with approval. Describe scene, camera and motion. 4–10 seconds, 1280x720 or 720x1280."
            }
            "browser" => {
                "Control headless Chrome. navigate(url) or snapshot gives refs for click/type(text,submit)/select(value). Refresh refs after changes. evaluate runs expression; console/network show new events."
            }
            "skill_manage" => {
                "Manage skills by lowercase kebab name. create: full SKILL.md with name and description frontmatter. patch: unique old_string/new_string. file_path relative to skill. operations batches atomically. Prefer updating. No secrets."
            }
            "search_sessions" => {
                "Search earlier project chats by query or recent first. Read session by around (message number), query or offset. Dates YYYY-MM-DD."
            }
            "send_message" => "Steer a running agent by id or name at its next step.",
            "agent_status" => "Agent progress and questions. Pass id or name for full report.",
            "wait_for_agents" => {
                "Collect agent reports (default all, 900s). any_note also returns on progress or questions."
            }
            "stop_agent" => {
                "Ask an agent to finish within 90s. force stops immediately and risks lost work."
            }
            "task" | "skill" => {
                strip_field_help(&mut spec.schema);
                continue;
            }
            // Includes MCP, LSP and unfamiliar or extension tools.
            _ => continue,
        };
        spec.description = summary.into();
        strip_field_help(&mut spec.schema);
    }
}

fn strip_field_help(schema: &mut serde_json::Value) {
    if let Some(props) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        for field in props.values_mut() {
            if let Some(field) = field.as_object_mut() {
                field.remove("description");
            }
            strip_field_help(field);
        }
    }
    if let Some(items) = schema.get_mut("items") {
        strip_field_help(items);
    }
}

/// Keep the review tools in the shared prefix when automatic learning is enabled.
pub fn preloaded(learning: bool) -> std::collections::BTreeSet<String> {
    if !learning {
        return Default::default();
    }
    [
        "skill_manage",
        "search_sessions",
        "remember",
        "recall",
        "user_profile",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// Only advertise tools the caller is already authorized to offer. Keep the
/// loader schema stable when new definitions join the end of the list.
pub fn catalog(specs: &[ToolSpec], loaded: &std::collections::BTreeSet<String>) -> Vec<ToolSpec> {
    let (mut core, deferred): (Vec<_>, Vec<_>) = specs.iter().cloned().partition(|t| {
        !matches!(
            t.name.as_str(),
            "skill_manage"
                | "search_sessions"
                | "browser"
                | "kanban"
                | "generate_image"
                | "generate_video"
                | "user_profile"
                | "remember"
                | "recall"
                | "forget"
                | "schedule"
                | "mixture"
                | "execute"
                | "desktop"
                | "websearch"
                | "webfetch"
                | "send_message"
                | "wait_for_agents"
                | "agent_status"
                | "stop_agent"
        )
    });
    if deferred.is_empty() || crate::org::get().disables_tool("load_tools") {
        return specs.to_vec();
    }
    let names: Vec<_> = deferred.iter().map(|t| &t.name).collect();
    core.push(ToolSpec {
        name: "load_tools".into(),
        description: "Load specialized tools by name for the next step. Request all needed names together.".into(),
        schema: serde_json::json!({"type":"object","properties":{"names":{"type":"array","items":{"type":"string","enum":names}}},"required":["names"]}),
    });
    core.extend(deferred.into_iter().filter(|t| loaded.contains(&t.name)));
    core
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn short_help_preserves_argument_names_constraints_and_extensions() {
        let schema = json!({
            "type":"object",
            "properties":{
                "description":{"type":"string","description":"Short name."},
                "items":{"type":"array","items":{"type":"object","required":["id"],
                    "properties":{"id":{"type":"integer","enum":[1,2],"description":"Which one."}}}}
            },
            "required":["description"]
        });
        let tool = |name: &str| ToolSpec {
            name: name.into(),
            description: "Catalog".into(),
            schema: schema.clone(),
        };
        let mut specs = [tool("bash"), tool("task"), tool("mcp__server__bash")];
        descriptions(&mut specs);
        let mut expected = schema.clone();
        expected["properties"]["description"] = json!({"type":"string"});
        expected["properties"]["items"]["items"]["properties"]["id"] =
            json!({"type":"integer","enum":[1,2]});
        assert_eq!(specs[0].schema, expected);
        assert_eq!(specs[1].schema, expected);
        assert_eq!(specs[1].description, "Catalog");
        assert_eq!(specs[2].schema, schema);
        assert_eq!(specs[2].description, "Catalog");
    }
}
