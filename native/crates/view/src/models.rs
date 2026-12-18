use sha2::{Digest, Sha256};
use std::cmp::Reverse;

pub fn slot(name: &str) -> u8 {
    let key = name.to_lowercase();
    match key.as_str() {
        "gpt-6-astra" => 0,
        "gpt-5.6-sol" => 1,
        "gpt-5.6-terra" => 2,
        "gpt-5.6-luna" => 3,
        "gpt-6-sol" => 4,
        "gpt-6-luna" => 5,
        "gpt-6.1-sol" => 6,
        "gpt-6.1-terra" => 8,
        "gpt-6.2-astra" => 9,
        "gpt-6.2-sol" => 10,
        "gpt-6.3-astra" => 11,
        _ => [0, 1, 2, 3, 4, 5, 6, 8][usize::from(Sha256::digest(key.as_bytes())[7]) % 8],
    }
}
pub fn color(name: &str) -> String {
    format!("var(--model-{})", slot(name))
}

pub fn model_order(name: &str) -> (bool, Reverse<[u64; 4]>, u8, String, String) {
    let key = name.to_lowercase();
    if let Some(model) = key.strip_prefix("gpt-") {
        let (generation, tier) = model.split_once('-').unwrap_or((model, ""));
        let mut v = [0; 4];
        for (i, s) in generation.split('.').enumerate() {
            let Ok(n) = s.parse::<u64>() else {
                return (true, Reverse([0; 4]), 0, key, name.into());
            };
            if i < 4 {
                v[i] = n;
            }
        }
        let rank = match tier.split('-').next().unwrap_or("") {
            "astra" => 0,
            "" | "sol" => 1,
            "terra" => 2,
            "luna" => 3,
            "mini" => 4,
            _ => 100,
        };
        (false, Reverse(v), rank, tier.into(), name.into())
    } else {
        (true, Reverse([0; 4]), 0, key, name.into())
    }
}
