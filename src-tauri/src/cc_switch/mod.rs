//! CC Switch 4.0.62, MIT. Origin and local changes: third_party/cc-switch/sources.json.
pub(crate) mod api_format;
#[cfg(test)]
mod floor;
pub(crate) mod jsonc_document;
pub(crate) mod opencode;
pub(crate) mod patch;
pub(crate) mod pi;

#[cfg(test)]
mod tests {
    use super::api_format::ApiFormat;
    #[test]
    fn api_format_maps_explicit_and_default_protocols_per_app() -> Result<(), String> {
        // CC Switch src-tauri/src/deeplink/tests.rs:1066, cases used by Turbo.
        for (api, sdk, pi) in [
            ("anthropic", "@ai-sdk/anthropic", "anthropic-messages"),
            (
                "openai_chat",
                "@ai-sdk/openai-compatible",
                "openai-completions",
            ),
            ("openai_responses", "@ai-sdk/openai", "openai-responses"),
            ("gemini_native", "@ai-sdk/google", "google-generative-ai"),
        ] {
            let format = ApiFormat::parse(api)?;
            assert_eq!(format.open_code(false), sdk);
            assert_eq!(format.pi(), pi);
        }
        Ok(())
    }
}
