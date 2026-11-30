//! ST-219: the content hash a card records when push syncs it.
use serde_json::Value;

pub(crate) struct Fingerprint<'a> {
    #[allow(dead_code)]
    config: &'a Value,
}
impl<'a> Fingerprint<'a> {
    pub(crate) fn new(config: &'a Value) -> Self {
        Self { config }
    }
    pub(crate) fn of(&self, _story: &Value) -> Result<String, String> {
        Ok(String::new())
    }
}
