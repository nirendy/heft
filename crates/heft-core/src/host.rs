use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt;

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostId(Cow<'static, str>);

impl HostId {
    pub const LOCAL: Self = Self(Cow::Borrowed("local"));

    pub fn ssh(target: &str) -> Self {
        Self(Cow::Owned(format!("ssh:{target}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn short_name(&self) -> &str {
        self.0.strip_prefix("ssh:").unwrap_or(&self.0)
    }
}

impl From<&str> for HostId {
    fn from(id: &str) -> Self {
        Self(Cow::Owned(id.to_owned()))
    }
}

impl Default for HostId {
    fn default() -> Self {
        Self::LOCAL
    }
}

impl fmt::Display for HostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
