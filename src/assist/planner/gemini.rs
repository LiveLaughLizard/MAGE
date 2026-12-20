//! Translate the planner's bounded chat turns to Gemini generateContent.

use super::INVALID;
use serde_json::{Value, json};

pub(super) fn request(body: &Value) -> Result<Value, String> {
    let cap = body["max_tokens"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or(INVALID)?;
    let messages = body["messages"].as_array().ok_or(INVALID)?;
    let mut instructions = Vec::new();
    let mut contents = Vec::new();
    let mut image = false;
    for (i, message) in messages.iter().enumerate() {
        let role = match message["role"].as_str() {
            Some("system") if contents.is_empty() => {
                let text = message["content"].as_str().ok_or(INVALID)?;
                instructions.push(json!({"text":text}));
                continue;
            }
            Some("user") => "user",
            Some("assistant") => "model",
            _ => return Err(INVALID.into()),
        };
        let mut parts = Vec::new();
        match &message["content"] {
            Value::String(text) => parts.push(json!({"text":text})),
            Value::Array(items) if role == "user" && i + 1 == messages.len() => {
                for item in items {
                    match item["type"].as_str() {
                        Some("text") => {
                            let text = item["text"].as_str().ok_or(INVALID)?;
                            parts.push(json!({"text":text}));
                        }
                        Some("image_url") if !image => {
                            let data = item["image_url"]["url"]
                                .as_str()
                                .and_then(|url| url.strip_prefix("data:image/png;base64,"))
                                .filter(|s| !s.is_empty())
                                .ok_or(INVALID)?;
                            image = true;
                            parts.push(json!({"inlineData":{"mimeType":"image/png","data":data}}));
                        }
                        _ => return Err(INVALID.into()),
                    }
                }
            }
            _ => return Err(INVALID.into()),
        }
        if !parts
            .iter()
            .any(|p| p["text"].as_str().is_some_and(|s| !s.trim().is_empty()))
        {
            return Err(INVALID.into());
        }
        contents.push(json!({"role":role,"parts":parts}));
    }
    if instructions.is_empty() || contents.last().is_none_or(|c| c["role"] != "user") {
        return Err(INVALID.into());
    }
    let mut native = json!({
        "systemInstruction":{"parts":instructions},
        "contents":contents,
        "generationConfig":{"maxOutputTokens":cap,"candidateCount":1}
    });
    if let Some(tools) = body.get("tools") {
        let [tool] = tools.as_array().ok_or(INVALID)?.as_slice() else {
            return Err(INVALID.into());
        };
        let function = &tool["function"];
        if !image
            || tool["type"] != "function"
            || function["name"] != "propose_actions"
            || !function["parameters"].is_object()
        {
            return Err(INVALID.into());
        }
        let description = function["description"].as_str().ok_or(INVALID)?;
        native["tools"] = json!([{"functionDeclarations":[{
            "name":"propose_actions","description":description,
            "parametersJsonSchema":function["parameters"]
        }]}]);
    }
    Ok(native)
}

fn check_safety(value: &Value) -> Result<(), String> {
    if !value.is_object() || value.get("blockReason").is_some() {
        return Err(INVALID.into());
    }
    if let Some(ratings) = value.get("safetyRatings") {
        for rating in ratings.as_array().ok_or(INVALID)? {
            if !rating.is_object() || rating.get("blocked").is_some_and(|b| b != false) {
                return Err(INVALID.into());
            }
        }
    }
    Ok(())
}

pub(super) fn response(reply: &Value) -> Result<Value, String> {
    if reply.get("error").is_some() {
        return Err(INVALID.into());
    }
    if let Some(feedback) = reply.get("promptFeedback") {
        check_safety(feedback)?;
    }
    let [candidate] = reply["candidates"].as_array().ok_or(INVALID)?.as_slice() else {
        return Err(INVALID.into());
    };
    check_safety(candidate)?;
    let content = &candidate["content"];
    if candidate["finishReason"] != "STOP" || content["role"] != "model" {
        return Err(INVALID.into());
    }
    let mut text = String::new();
    let mut call = None;
    for part in content["parts"].as_array().ok_or(INVALID)? {
        // A thought signature is metadata, not an extra output. Never turn a
        // thought, function result or executable code into an answer.
        if part.as_object().ok_or(INVALID)?.keys().any(|key| {
            !matches!(
                key.as_str(),
                "text" | "functionCall" | "thought" | "thoughtSignature"
            )
        }) {
            return Err(INVALID.into());
        }
        let thought = match part.get("thought") {
            None => false,
            Some(flag) => flag.as_bool().ok_or(INVALID)?,
        };
        match (part.get("text"), part.get("functionCall")) {
            (Some(Value::String(s)), None) => {
                if !thought {
                    text.push_str(s);
                }
            }
            (None, Some(f)) if !thought && call.is_none() => {
                if f["name"] != "propose_actions"
                    || !f["args"].is_object()
                    || f.as_object()
                        .ok_or(INVALID)?
                        .keys()
                        .any(|key| !matches!(key.as_str(), "name" | "args" | "id" | "willContinue"))
                    || f.get("willContinue").is_some_and(|v| v != false)
                {
                    return Err(INVALID.into());
                }
                call = Some(json!({"type":"function","function":{
                    "name":"propose_actions","arguments":f["args"].to_string()
                }}));
            }
            _ => return Err(INVALID.into()),
        }
    }
    let mut message = json!({"role":"assistant","content":text});
    let finish = match call {
        Some(call) if text.trim().is_empty() => {
            message["tool_calls"] = json!([call]);
            "tool_calls"
        }
        None if !text.trim().is_empty() => "stop",
        _ => return Err(INVALID.into()),
    };
    let mut chat = json!({"choices":[{"finish_reason":finish,"message":message}]});
    // Missing counts must stay absent so the planner keeps its reservation.
    if let Some(usage) = reply.get("usageMetadata") {
        let counts = usage.as_object().ok_or(INVALID)?;
        let count = |key: &str| {
            counts
                .get(key)
                .map(|n| n.as_u64().ok_or(INVALID))
                .transpose()
        };
        if let Some(total) = count("totalTokenCount")? {
            chat["usage"]["total_tokens"] = json!(total);
        }
        if let Some(prompt) = count("promptTokenCount")? {
            chat["usage"]["prompt_tokens"] = json!(prompt);
        }
        let thoughts = count("thoughtsTokenCount")?.unwrap_or(0);
        if let Some(output) = count("candidatesTokenCount")? {
            let used = output.checked_add(thoughts).ok_or(INVALID)?;
            chat["usage"]["completion_tokens"] = json!(used);
        }
    }
    Ok(chat)
}

#[cfg(test)]
mod tests {
    use super::super::{Decision, decode};
    use super::*;

    #[test]
    fn keeps_pinned_instructions_history_and_only_the_requested_tools() {
        let mut body = json!({"max_tokens":123,"messages":[
            {"role":"system","content":"rules"},
            {"role":"system","content":"preferences"},
            {"role":"user","content":"question"},
            {"role":"assistant","content":"proposal only"},
            {"role":"user","content":[{"type":"text","text":"now?"}]}
        ]});
        let text = request(&body).unwrap();
        assert_eq!(text["generationConfig"]["maxOutputTokens"], 123);
        assert_eq!(
            text["systemInstruction"]["parts"],
            json!([{"text":"rules"},{"text":"preferences"}])
        );
        assert_eq!(text["contents"][1]["role"], "model");
        assert_eq!(text["contents"][2]["parts"][0]["text"], "now?");
        assert!(text.get("tools").is_none());
        body["tools"] = json!([{"type":"function","function":{
            "name":"propose_actions","description":"propose",
            "parameters":{"type":"object","required":["actions","expect_new"]}
        }}]);
        assert!(request(&body).is_err());
        let image = json!({
            "type":"image_url","image_url":{"url":"data:image/png;base64,iVBORw0KGgo="}
        });
        body["messages"][4]["content"]
            .as_array_mut()
            .unwrap()
            .push(image);
        let native = request(&body).unwrap();
        assert_eq!(
            native["contents"][2]["parts"][1]["inlineData"],
            json!({"mimeType":"image/png","data":"iVBORw0KGgo="})
        );
        assert_eq!(
            native["tools"][0]["functionDeclarations"][0]["parametersJsonSchema"],
            body["tools"][0]["function"]["parameters"]
        );
        body["tools"][0]["function"]["name"] = json!("shell");
        assert!(request(&body).is_err());
    }

    fn reply(parts: Value) -> Value {
        json!({"candidates":[{
            "finishReason":"STOP","content":{"role":"model","parts":parts}
        }]})
    }

    #[test]
    fn charges_thoughts_without_showing_them() {
        let mut native = reply(json!([
            {"thought":true,"text":"private"},{"text":"Not "},{"text":"verified."}
        ]));
        assert!(response(&native).unwrap().get("usage").is_none());
        native["usageMetadata"] = json!({
            "totalTokenCount":30,"candidatesTokenCount":3,"thoughtsTokenCount":7
        });
        let chat = response(&native).unwrap();
        assert_eq!(
            chat["usage"],
            json!({"total_tokens":30,"completion_tokens":10})
        );
        assert!(matches!(decode(&chat), Ok(Decision::Answer(s)) if s == "Not verified."));
    }

    #[test]
    fn only_complete_proposals_reach_the_existing_action_validator() {
        let call = json!({"functionCall":{"name":"propose_actions","args":{
            "actions":[{"action":"wait","ms":200}],"expect_new":"Next"
        }},"thoughtSignature":"signature"});
        let native = reply(json!([call]));
        let chat = response(&native).unwrap();
        assert!(matches!(
            decode(&chat),
            Ok(Decision::Actions(_, Some(super::super::Expectation::New(s)))) if s == "Next"
        ));
        let mut bad = native.clone();
        bad["candidates"][0]["content"]["parts"][0]["functionCall"]["args"]["actions"][0] =
            json!({"action":"shell"});
        assert!(response(&bad).and_then(|chat| decode(&chat)).is_err());
        for parts in [
            json!([]),
            json!([call, call]),
            json!([{"text":"done"},call]),
            json!([{"thought":true,"text":"done"}]),
            json!([{"functionResponse":{"name":"propose_actions"}}]),
            json!([{"functionCall":{"name":"shell","args":{}}}]),
            json!([{"functionCall":{"name":"propose_actions","args":"{}"}}]),
            json!([{"functionCall":{"name":"propose_actions","args":{},"partialArgs":[]}}]),
            json!([{"functionCall":{"name":"propose_actions","args":{},"partial_args":[]}}]),
            json!([{"functionCall":{"name":"propose_actions","args":{},"willContinue":true}}]),
            json!([{"functionCall":{"name":"propose_actions","args":{},"will_continue":true}}]),
        ] {
            assert!(response(&reply(parts)).is_err());
        }
        let candidate = &native["candidates"][0];
        let mut bad = native.clone();
        bad["candidates"] = json!([candidate, candidate]);
        assert!(response(&bad).is_err());
        for reason in ["MAX_TOKENS", "SAFETY", "MALFORMED_FUNCTION_CALL"] {
            let mut bad = native.clone();
            bad["candidates"][0]["finishReason"] = json!(reason);
            assert!(response(&bad).is_err());
        }
        let mut bad = native.clone();
        bad["promptFeedback"] = json!({"blockReason":"SAFETY"});
        assert!(response(&bad).is_err());
        let mut bad = native;
        bad["candidates"][0]["safetyRatings"] = json!([{"blocked":true}]);
        assert!(response(&bad).is_err());
    }
}
