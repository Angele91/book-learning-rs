//! One tiny structured call through `claude -p`, to check the subscription
//! path end to end. `cargo run -p bl-ai --example cli_probe`
use bl_ai::{Claude, Structured};
use serde_json::json;

fn main() {
    let mut c = Claude::new("claude-haiku-5-5".into(), None);
    c.subscription_fallback = true;
    let req = Structured {
        system: "Answer with JSON only.".into(),
        prompt: "How many legs does a spider have?".into(),
        schema: json!({"type": "object", "properties": {"legs": {"type": "integer"}}, "required": ["legs"], "additionalProperties": false}),
        effort: "low".into(),
        max_tokens: 200,
    };
    let t = std::time::Instant::now();
    println!("{:?} in {:?}", c.structured(&req), t.elapsed());
}
