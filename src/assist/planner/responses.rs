//! Translate only the visual planner's single-turn, non-streaming wire format.

use super::INVALID;
use serde_json::{Value, json};

pub(super) fn request(body: &Value) -> Result<Value, String> {
    let error = "Invalid visual planner request.";
    let messages = body["messages"].as_array().ok_or(error)?;
    let (current, history) = messages.split_last().ok_or(error)?;
    let parts = current["content"].as_array().ok_or(error)?;
    if current["role"] != "user" || parts.first().ok_or(error)?["type"] != "text" {
        return Err(error.into());
    }
    let mut wire = json!({
        "model": body["model"], "max_output_tokens": body["max_tokens"],
        "stream": false, "store": false,
    });
    let mut content = vec![json!({
        "type":"input_text", "text":parts[0]["text"].as_str().ok_or(error)?
    })];
    match parts.as_slice() {
        [_] if body.get("tools").is_none() => (),
        [_, image] if image["type"] == "image_url" => {
            let url = image["image_url"]["url"]
                .as_str()
                .filter(|url| {
                    url.strip_prefix("data:image/png;base64,")
                        .is_some_and(|data| !data.is_empty())
                })
                .ok_or(error)?;
            content.push(json!({"type":"input_image", "image_url":url}));
        }
        _ => return Err(error.into()),
    }
    if let Some(tools) = body.get("tools") {
        let [tool] = tools.as_array().ok_or(error)?.as_slice() else {
            return Err(error.into());
        };
        let function = &tool["function"];
        if tool["type"] != "function"
            || function["name"] != "propose_actions"
            || !function["description"].is_string()
            || !function["parameters"].is_object()
        {
            return Err(error.into());
        }
        // Responses otherwise makes optional fields such as expect_new mandatory.
        wire["tools"] = json!([{
            "type":"function", "name":function["name"], "strict":false,
            "description":function["description"], "parameters":function["parameters"]
        }]);
        wire["parallel_tool_calls"] = json!(false);
    }
    // Keep every pinned system message and the text history in their original order.
    let mut input = Vec::with_capacity(messages.len());
    for message in history {
        let role = message["role"].as_str().ok_or(error)?;
        if !matches!(role, "system" | "user" | "assistant") {
            return Err(error.into());
        }
        let text = message["content"].as_str().ok_or(error)?;
        input.push(json!({"role":role,"content":text}));
    }
    let mut user = json!({"role":"user"});
    user["content"] = Value::Array(content);
    input.push(user);
    wire["input"] = Value::Array(input);
    Ok(wire)
}

pub(super) fn response(reply: &Value) -> Result<Value, String> {
    if reply["status"] != "completed"
        || !reply["error"].is_null()
        || !reply["incomplete_details"].is_null()
    {
        return Err(INVALID.into());
    }
    let mut choice = None;
    for item in reply["output"].as_array().ok_or(INVALID)? {
        if item.get("status").is_some_and(|s| s != "completed") {
            return Err(INVALID.into());
        }
        if item["type"] == "reasoning" {
            continue;
        }
        if choice.is_some() {
            return Err(INVALID.into());
        }
        choice = Some(match item["type"].as_str() {
            Some("message") if item["role"] == "assistant" => {
                let [part] = item["content"].as_array().ok_or(INVALID)?.as_slice() else {
                    return Err(INVALID.into());
                };
                if part["type"] != "output_text" {
                    return Err(INVALID.into());
                }
                json!({"finish_reason":"stop","message":{
                    "role":"assistant", "content":part["text"].as_str().ok_or(INVALID)?
                }})
            }
            Some("function_call") => json!({"finish_reason":"tool_calls","message":{
                "role":"assistant", "tool_calls":[{"type":"function","function":{
                    "name":item["name"], "arguments":item["arguments"]
                }}]
            }}),
            _ => return Err(INVALID.into()),
        });
    }
    let usage = &reply["usage"];
    if !usage.is_null()
        && (!usage.is_object()
            || ["input_tokens", "output_tokens", "total_tokens"]
                .iter()
                .any(|key| usage.get(*key).is_some_and(|n| !n.is_u64())))
    {
        return Err(INVALID.into());
    }
    Ok(json!({
        "choices":[choice.ok_or(INVALID)?],
        "usage":{
            "prompt_tokens":usage["input_tokens"],
            "completion_tokens":usage["output_tokens"],
            "total_tokens":usage["total_tokens"]
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::super::{Decision, decode};
    use super::*;

    #[test]
    fn preserves_pinned_prompts_and_only_offers_actions_with_a_frame() {
        let mut body = json!({
            "model":"vision","max_tokens":64,"stream":false,
            "messages":[
                {"role":"system","content":"safety"},
                {"role":"system","content":"goal"},
                {"role":"assistant","content":"previous answer"},
                {"role":"user","content":[{"type":"text","text":"what now?"}]}
            ]
        });
        let follow = request(&body).unwrap();
        assert_eq!(follow["model"], "vision");
        assert_eq!(follow["max_output_tokens"], 64);
        assert_eq!(follow["store"], false);
        assert_eq!(follow["stream"], false);
        for key in ["tools", "parallel_tool_calls", "messages", "max_tokens"] {
            assert!(follow.get(key).is_none());
        }
        for i in 0..3 {
            assert_eq!(follow["input"][i], body["messages"][i]);
        }
        assert_eq!(
            follow["input"][3],
            json!({"role":"user","content":[{"type":"input_text","text":"what now?"}]})
        );
        let url = "data:image/png;base64,AA==";
        body["messages"][3]["content"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"image_url","image_url":{"url":url}}));
        assert!(request(&body).unwrap().get("tools").is_none());
        body["tools"] = json!([{"type":"function","function":{
            "name":"propose_actions","description":"Propose a batch.",
            "parameters":{"type":"object","required":["actions"]}
        }}]);
        let frame = request(&body).unwrap();
        assert_eq!(
            frame["input"][3]["content"][1],
            json!({"type":"input_image","image_url":url})
        );
        assert_eq!(frame["parallel_tool_calls"], false);
        assert_eq!(
            frame["tools"],
            json!([{"type":"function","name":"propose_actions","strict":false,
                "description":"Propose a batch.","parameters":{"type":"object","required":["actions"]}
            }])
        );
    }

    fn call() -> Value {
        json!({"type":"function_call","name":"propose_actions","status":"completed",
            "arguments":r#"{"actions":[{"action":"wait","ms":200}]}"#})
    }

    #[test]
    fn rejects_stale_images_and_remote_or_empty_frames() {
        let mut body = json!({"model":"vision","max_tokens":64,"messages":[
            {"role":"system","content":"rules"},
            {"role":"user","content":[{"type":"input_image","image_url":"data:image/png;base64,AA=="}]},
            {"role":"user","content":[{"type":"text","text":"now?"}]}
        ]});
        assert!(request(&body).is_err());
        body["messages"][1]["content"] = json!("previous question");
        for url in ["https://example.org/frame.png", "data:image/png;base64,"] {
            body["messages"][2]["content"] = json!([
                {"type":"text","text":"now?"},
                {"type":"image_url","image_url":{"url":url}}
            ]);
            assert!(request(&body).is_err());
        }
    }

    #[test]
    fn accounts_for_reasoning_and_keeps_action_validation_in_decode() {
        let mut reply = json!({"status":"completed","output":[
            {"type":"reasoning","summary":[]},
            {"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]}
        ],"usage":{"input_tokens":40,"output_tokens":12,"total_tokens":52}});
        let chat = response(&reply).unwrap();
        assert_eq!(
            chat["usage"],
            json!({"prompt_tokens":40,"completion_tokens":12,"total_tokens":52})
        );
        assert!(matches!(decode(&chat), Ok(Decision::Answer(s)) if s == "Done"));
        reply["output"][1] = call();
        assert!(matches!(
            decode(&response(&reply).unwrap()),
            Ok(Decision::Actions(_, None))
        ));
        reply["output"][1]["arguments"] = json!(r#"{"actions":[]}"#);
        assert!(decode(&response(&reply).unwrap()).is_err());
    }

    #[test]
    fn rejects_truncation_refusals_and_ambiguous_outputs() {
        let text = json!({"type":"message","role":"assistant","content":[
            {"type":"output_text","text":"Done"}
        ]});
        let refusal = json!({"type":"message","role":"assistant","content":[
            {"type":"refusal","refusal":"No"}
        ]});
        for output in [
            json!([]),
            json!([refusal]),
            json!([refusal, call()]),
            json!([call(), call()]),
            json!([call(), text]),
            json!([text, text]),
            json!([{"type":"reasoning"}]),
        ] {
            assert!(response(&json!({"status":"completed","output":output})).is_err());
        }
        let mut reply = json!({"status":"incomplete","output":[call()]});
        assert!(response(&reply).is_err());
        reply["status"] = json!("completed");
        reply["output"][0]["status"] = json!("in_progress");
        assert!(response(&reply).is_err());
        for (key, value) in [
            ("error", json!({"message":"private"})),
            ("incomplete_details", json!({"reason":"max_output_tokens"})),
            ("usage", json!({"output_tokens":-1,"total_tokens":1})),
        ] {
            let mut reply = json!({"status":"completed","output":[call()]});
            reply[key] = value;
            assert_eq!(response(&reply).unwrap_err(), INVALID);
        }
    }
}
