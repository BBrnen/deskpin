//! Argon2id Admin PIN hashing, validation, and 5-try / 60-second rate-limit lockout.

use anyhow::{Result, anyhow, bail};
use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

pub const PIN_MIN_LEN: usize = 4;
pub const PIN_MAX_LEN: usize = 12;
pub const PIN_MAX_TRIES: u32 = 5;
pub const PIN_LOCKOUT_SECS: i64 = 60;

/// Admin PIN: 4 to 12 ASCII digits.
pub fn pin_ok(pin: &str) -> bool {
    (PIN_MIN_LEN..=PIN_MAX_LEN).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

pub fn hash_pin(pin: &str) -> Result<String> {
    if !pin_ok(pin) {
        bail!("PIN must be {PIN_MIN_LEN} to {PIN_MAX_LEN} digits");
    }
    let hash = Argon2::default()
        .hash_password(pin.as_bytes())
        .map_err(|e| anyhow!("hashing admin PIN: {e}"))?;
    Ok(hash.to_string())
}

pub fn verify_pin(hash: &str, pin: &str) -> bool {
    if !pin_ok(pin) || hash.trim().is_empty() {
        return false;
    }
    Argon2::default()
        .verify_password(pin.as_bytes(), hash)
        .is_ok()
}

/// Tracks consecutive wrong admin PINs and enforces a 60-second cooldown after 5 failures.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PinTries {
    wrong: u32,
    wait_until: i64,
}

impl PinTries {
    /// Seconds remaining before another PIN attempt is permitted, if locked out.
    pub fn wait_left(&self, now: i64) -> Option<i64> {
        (self.wait_until > now).then(|| self.wait_until - now)
    }

    /// Records a failed attempt. Returns `true` when this failure triggers the 60-second lockout.
    pub fn record_wrong(&mut self, now: i64) -> bool {
        self.wrong += 1;
        if self.wrong < PIN_MAX_TRIES {
            return false;
        }
        *self = Self {
            wrong: 0,
            wait_until: now + PIN_LOCKOUT_SECS,
        };
        true
    }

    pub fn remaining_before_lockout(&self) -> u32 {
        PIN_MAX_TRIES.saturating_sub(self.wrong)
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_validation_enforces_4_to_12_digits() {
        for good in ["1234", "000000", "987654321012"] {
            assert!(pin_ok(good), "{good}");
        }
        for bad in ["", "123", "1234567890123", "123a", "12 34", "-1234"] {
            assert!(!pin_ok(bad), "{bad}");
        }
    }

    #[test]
    fn argon2id_hash_and_verify_round_trip() {
        let hash = hash_pin("2580").unwrap();
        assert!(hash.starts_with("$argon2id$"), "{hash}");
        assert!(verify_pin(&hash, "2580"));
        assert!(!verify_pin(&hash, "2581"));
        assert!(!verify_pin("not-a-hash", "2580"));
    }

    #[test]
    fn rate_limit_locks_after_5_wrong_tries_for_60_secs() {
        let mut tries = PinTries::default();
        assert_eq!(tries.wait_left(1000), None);
        for i in 0..4 {
            assert!(!tries.record_wrong(1000 + i));
            assert_eq!(tries.wait_left(1000 + i), None);
        }
        assert!(tries.record_wrong(1004));
        assert_eq!(tries.wait_left(1004), Some(60));
        assert_eq!(tries.wait_left(1034), Some(30));
        assert_eq!(tries.wait_left(1064), None);
        tries.reset();
        assert_eq!(tries.remaining_before_lockout(), PIN_MAX_TRIES);
    }
}
