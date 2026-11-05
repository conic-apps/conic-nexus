// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use rand_core::{OsRng, TryRngCore};

const FORMAT: &str = "U/XXXX-XXXX-XXXX-XXXX";
const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const BASE: u128 = 34;
const DIGITS: u32 = 16;
const SYMBOLS: u128 = BASE.pow(DIGITS);

/// A player-facing room token and the EasyTier mesh credentials derived from
/// it. The format is fixed for cross-implementation compatibility: the 16
/// digits after `U/` encode a 128-bit value in base 34 (I/O letters are read as
/// 1/0), and a valid code must be divisible by 7. The first eight digits seed
/// the mesh network name and the last eight seed the network secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub code: String,
    pub network: String,
    pub secret: String,
}

impl Room {
    pub fn mint() -> Room {
        let mut bytes = [0u8; 16];
        OsRng
            .try_fill_bytes(&mut bytes)
            .expect("OS RNG must be available");
        let mut value = u128::from_be_bytes(bytes) % SYMBOLS;
        value -= value % 7;
        Room::from_value(value)
    }

    pub fn parse(text: &str) -> Option<Room> {
        let upper = text.to_ascii_uppercase();
        let bytes = upper.as_bytes();
        let window = bytes
            .windows(FORMAT.len())
            .find(|window| window[0] == b'U' && window[1] == b'/')?;

        let mut digits = [0u8; DIGITS as usize];
        let mut cursor = 0usize;
        for (index, ch) in window[2..].iter().enumerate() {
            if index == 4 || index == 9 || index == 14 {
                if *ch != b'-' {
                    return None;
                }
            } else {
                digits[cursor] = normalize(*ch)?;
                cursor += 1;
            }
        }

        let mut value = 0u128;
        for &digit in digits.iter().rev() {
            value = value.checked_mul(BASE)?.checked_add(digit as u128)?;
        }
        (value % 7 == 0).then_some(Room::from_value(value))
    }

    pub fn is_valid(text: &str) -> bool {
        Room::parse(text).is_some()
    }

    fn from_value(mut value: u128) -> Room {
        let mut code = String::with_capacity(FORMAT.len());
        code.push_str("U/");
        let mut network = String::with_capacity("scaffolding-mc-XXXX-XXXX".len());
        network.push_str("scaffolding-mc-");
        let mut secret = String::with_capacity("XXXX-XXXX".len());

        for i in 0..DIGITS {
            let ch = ALPHABET[(value % BASE) as usize] as char;
            value /= BASE;

            if i == 4 || i == 8 || i == 12 {
                code.push('-');
            }
            code.push(ch);

            if i < 8 {
                if i == 4 {
                    network.push('-');
                }
                network.push(ch);
            } else {
                if i == 12 {
                    secret.push('-');
                }
                secret.push(ch);
            }
        }

        debug_assert_eq!(value, 0);
        debug_assert_eq!(code.len(), FORMAT.len());

        Room {
            code,
            network,
            secret,
        }
    }
}

fn normalize(ch: u8) -> Option<u8> {
    let ch = match ch {
        b'I' => b'1',
        b'O' => b'0',
        _ => ch,
    };
    ALPHABET
        .iter()
        .position(|&candidate| candidate == ch)
        .map(|index| index as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mint_parse_round_trip() {
        for _ in 0..256 {
            let room = Room::mint();
            assert_eq!(room.code.len(), FORMAT.len());
            assert!(room.code.starts_with("U/"));

            let parsed = Room::parse(&room.code).expect("round trip");
            assert_eq!(parsed, room);
            assert_eq!(
                parsed.network,
                format!("scaffolding-mc-{}", &room.code[2..11])
            );
            assert_eq!(
                parsed.secret,
                format!("{}-{}", &room.code[12..16], &room.code[17..21])
            );
        }
    }

    #[test]
    fn parse_tolerates_prefix_and_case() {
        let room = Room::mint();
        let lower = room.code.to_ascii_lowercase();
        let with_prefix = format!("[SCANNING] {lower}");
        assert_eq!(Room::parse(&with_prefix), Some(room));
    }

    #[test]
    fn parse_rejects_invalid() {
        assert!(Room::parse("").is_none());
        assert!(Room::parse("X/AAAA-AAAA-AAAA-AAAA").is_none());
        assert!(Room::parse("U/AAAA-AAAA-AAAA-AAA").is_none());
        assert!(Room::parse("U/AAAA AAAA AAAA AAAA").is_none());
        assert!(Room::parse("U/AAAA-AAAA+AAAA-AAAA").is_none());
        assert!(Room::parse("U/0000-0000-0000-0001").is_none());
    }
}
