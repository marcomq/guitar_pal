use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Version {
    major: u16,
    minor: u16,
}

pub(super) const V1_0: Version = Version { major: 1, minor: 0 };
pub(super) const VERSION: Version = V1_0;

impl Version {
    pub fn check_peer(self) -> Result<()> {
        ensure!(
            self.major == VERSION.major,
            "Incompatible Guitar Pal protocol {}.{}. This device uses {}.{}",
            self.major,
            self.minor,
            VERSION.major,
            VERSION.minor
        );
        Ok(())
    }

    pub fn common(self, peer: Self) -> Result<Self> {
        peer.check_peer()?;
        Ok(Self { major: self.major, minor: self.minor.min(peer.minor) })
    }

    pub fn check_command(self, introduced: Self) -> Result<()> {
        ensure!(
            self.supports(introduced),
            "Command requires Guitar Pal protocol {}.{}",
            introduced.major,
            introduced.minor
        );
        Ok(())
    }

    fn supports(self, required: Self) -> bool {
        self.major == required.major && self.minor >= required.minor
    }

    pub fn check(self) -> Result<()> {
        ensure!(
            VERSION.supports(self),
            "Incompatible Guitar Pal protocol {}.{}. This device supports {}.{}",
            self.major,
            self.minor,
            VERSION.major,
            VERSION.minor
        );
        Ok(())
    }
}

#[test]
fn supports_current_version_and_rejects_other_major_or_newer_minor() {
    assert!(VERSION.check().is_ok());
    assert!(V1_0.common(Version { major: 1, minor: 1 }).unwrap() == V1_0);
    assert!(V1_0.check_command(Version { major: 1, minor: 1 }).is_err());
    assert!(Version { major: 2, minor: 0 }.check().is_err());
    assert!(Version { major: 1, minor: 2 }.check().is_err());
}
