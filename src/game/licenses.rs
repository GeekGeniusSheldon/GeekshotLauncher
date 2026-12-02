use crate::home;
use anyhow::{Result, bail};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{path::Path, sync::LazyLock};

#[derive(Clone, Copy)]
pub(super) struct License {
    pub setting: &'static str,
    pub receipt: Option<(&'static str, &'static str)>,
    pub summary: &'static str,
    pub document: &'static str,
    pub source: Option<&'static str>,
}

pub(super) fn for_module(key: &str, windows: bool) -> Result<License> {
    Ok(match key {
        "dlss" => License {
            setting: "dlssLicense",
            receipt: Some(("nvidia", "9981c6350dc58c0ce21f024fd65e31e851c31689")),
            summary: crate::i18n::key(
                "The builder downloads NVIDIA's DLSS SDK v310.9.16. Its runtime files stay on this PC with your build.",
            ),
            document: include_str!("../../assets/licenses/NVIDIA-DLSS.txt"),
            source: Some(
                "https://github.com/NVIDIA/DLSS/blob/9981c6350dc58c0ce21f024fd65e31e851c31689/LICENSE.txt",
            ),
        },
        "fsr4" if windows => License {
            setting: "fsrLicense",
            receipt: Some(("amd", "7539ae8b6568ad29ed78a753404351daf3b5cca7")),
            summary: crate::i18n::key(
                "The builder downloads AMD's signed FSR 4 Vulkan runtime from FidelityFX SDK v2.4.0 and includes AMD's licence with your build.",
            ),
            document: include_str!("../../assets/licenses/AMD-FSR.md"),
            source: Some(
                "https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/docs/license.md",
            ),
        },
        "fsr4" => License {
            setting: "fsrLinuxNotice",
            receipt: None,
            summary: crate::i18n::key(
                "Choose your Vulkan FSR 4 library to use it with this build.",
            ),
            document: "On Linux the builder compiles FSR 4 into the game's Vulkan renderer. The game loads amd_fidelityfx_upscaler_vk.so from your build folder. Choose a library you can use under its own terms. The launcher copies it to the build folder on this PC.",
            source: None,
        },
        "xess" if windows => License {
            setting: "xessLicense",
            receipt: Some(("intel", "de0fb9c1c510661c571164e1418ceca8101dab69")),
            summary: crate::i18n::key(
                "The builder downloads Intel's signed XeSS Super Resolution library 2.0.2.68 and includes Intel's licence and third-party notices with your build.",
            ),
            document: concat!(
                include_str!("../../assets/licenses/Intel-XeSS.txt"),
                "\n\n",
                include_str!("../../assets/licenses/Intel-XeSS-notices.txt"),
            ),
            source: Some(
                "https://github.com/intel/xess/blob/de0fb9c1c510661c571164e1418ceca8101dab69/LICENSE.txt",
            ),
        },
        _ => bail!("This module is unavailable on this platform."),
    })
}

/// DLSS Frame Generation through NVIDIA Streamline: a second, optional licence that goes with the NVIDIA DLSS
/// module, with a dialog of its own, but not a module of its own. The profile's receipt `licenses.streamline` at its pin (the commit of
/// Streamline's v2.14.16 tag) is the consent, which the launcher writes and the builder never does; the choice
/// is the profile's `"streamline": true`. The builder places Streamline's runtime beside the game only with both.
pub(super) static STREAMLINE: LazyLock<License> = LazyLock::new(|| License {
    setting: "streamlineLicense",
    receipt: Some(("streamline", "625db07d4bca5abc67d781c42af7e7fb0761f1b6")),
    summary: crate::i18n::key(
        "The builder downloads NVIDIA Streamline 2.14.16 from NVIDIA and places its DLSS Frame Generation runtime beside the game. It needs an RTX 40 series card or later. Its DLSS Frame Generation file is under the same NVIDIA licence as DLSS. You must be an adult to accept NVIDIA's SDK licence. Streamline's own files come under a second licence, the one below: NVIDIA's SDK licence, then Streamline's MIT licence.",
    ),
    // NVIDIA's SDK licence (bin/x64/reflex.license.txt of streamline-sdk-v2.14.16.zip), then Streamline's
    // own licence.txt: see assets/licenses/SOURCES.
    document: STREAMLINE_DOCUMENT.as_str(),
    // The SDK licence ships only in the release zip, so the link is the release, not a file at the pin.
    source: Some("https://github.com/NVIDIA-RTX/Streamline/releases/tag/v2.14.16"),
});

const REFLEX: &[u8] = include_bytes!("../../assets/licenses/NVIDIA-Reflex.txt");

// NVIDIA's text ends with a dozen empty lines: shown as they are, they would fill the licence box and hide
// Streamline's own licence below them.
static STREAMLINE_DOCUMENT: LazyLock<String> = LazyLock::new(|| {
    let mut document = windows_1252(REFLEX).trim_end().to_owned();
    document.push_str("\n\n");
    document.push_str(include_str!("../../assets/licenses/Streamline-MIT.txt"));
    document
});

/// NVIDIA ships its SDK licence as Windows-1252 text: the file stays byte for byte, and is decoded for display.
/// Only the bytes that text holds are mapped, so a new pin with another one fails its test instead of showing
/// a replacement character to the player.
fn windows_1252(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&byte| match byte {
            0x00..=0x7f => char::from(byte),
            0x92 => '\u{2019}',
            0x93 => '\u{201c}',
            0x94 => '\u{201d}',
            0x99 => '\u{2122}',
            0xa0 => '\u{a0}',
            _ => char::REPLACEMENT_CHARACTER,
        })
        .collect()
}

/// Whether an installation offers Streamline in its DLSS card: Windows only (Streamline has no Linux
/// runtime), and not on the stable channel while it is new.
pub(super) fn streamline_offered(windows: bool, channel: super::channel::Channel) -> bool {
    windows && channel != super::channel::Channel::Stable
}

pub(super) fn vendor(key: &str) -> Option<&'static str> {
    for_module(key, cfg!(windows))
        .ok()?
        .receipt
        .map(|(vendor, _)| vendor)
}

pub(super) fn accepted(key: &str, settings: &serde_json::Value) -> bool {
    for_module(key, cfg!(windows)).is_ok_and(|license| settings[license.setting] == true)
}

impl License {
    /// Return whether to expand the document on this open. Viewing it never grants consent.
    pub fn first_view(&self, home: &Path) -> Result<bool> {
        let field = format!("{}Viewed", self.setting);
        let digest = format!("{:x}", Sha256::digest(self.document.as_bytes()));
        if home::settings(home)?[&field] == digest {
            return Ok(false);
        }
        home::patch_settings(home, &json!({ field: digest }))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // These are the licence file SHA-256 values pinned by the builder alongside its SDKs.
    #[test]
    fn embeds_the_vendor_documents_byte_for_byte() -> Result<()> {
        for (text, digest) in [
            (
                for_module("dlss", false)?.document,
                "d4216e39ebef5f9b50a6712ebb37beeb5379862a67733a9999c651f21592aaf0",
            ),
            (
                for_module("fsr4", true)?.document,
                "32357259b965d6a8001e9e508ba60eda6034027c5923a7d226ffbaff813c2bfb",
            ),
            (
                include_str!("../../assets/licenses/Intel-XeSS.txt"),
                "784be42c39a4a4d03cf85d88e15e59d75828fca773ce45b8dbfffbd7eaf208df",
            ),
            (
                include_str!("../../assets/licenses/Intel-XeSS-notices.txt"),
                "e8d8899dbfc4de0e8ca25560be9358e03c1405d7c956d20a1838c3c709b9b51c",
            ),
        ] {
            assert_eq!(format!("{:x}", Sha256::digest(text.as_bytes())), digest);
        }
        for name in ["dlss", "fsr4", "xess"] {
            let license = for_module(name, true)?;
            let (_, pin) = license.receipt.unwrap();
            assert!(license.source.unwrap().contains(&format!("/blob/{pin}/")));
        }
        let intel = for_module("xess", true)?;
        assert!(
            intel
                .document
                .starts_with(include_str!("../../assets/licenses/Intel-XeSS.txt"))
        );
        assert!(
            intel
                .document
                .ends_with(include_str!("../../assets/licenses/Intel-XeSS-notices.txt"))
        );
        Ok(())
    }

    // Streamline's two texts are the ones its release zip ships, as the builder pins them
    // (builder/crates/build-driver/src/runtimes.rs in Longshot).
    #[test]
    fn embeds_streamline_documents_byte_for_byte() {
        for (text, digest) in [
            (
                REFLEX,
                "ebf83c07fb3b2939908c3795d887afde3161c89a28ba391724efc784ce1bdabe",
            ),
            (
                &include_bytes!("../../assets/licenses/Streamline-MIT.txt")[..],
                "7b6f23e7d6f3ad6292f9308d2b42cdc3d82ae4e9b2abb55f230279d83bedd43d",
            ),
        ] {
            assert_eq!(format!("{:x}", Sha256::digest(text)), digest);
        }
        // Every byte of NVIDIA's Windows-1252 text is decoded: none shows as a replacement character.
        assert!(!STREAMLINE.document.contains(char::REPLACEMENT_CHARACTER));
        assert!(STREAMLINE.document.starts_with(
            "LICENSE AGREEMENT FOR NVIDIA SOFTWARE DEVELOPMENT KITS\r\n\r\nThis license agreement, including exhibits attached (\"Agreement\u{201d}) is a legal agreement"
        ));
        assert!(STREAMLINE.document.contains("NVIDIA\u{2122}"));
        assert_eq!(
            windows_1252(b"don\x92t \x93SDK\x94\xa0\x81"),
            "don\u{2019}t \u{201c}SDK\u{201d}\u{a0}\u{fffd}"
        );
    }

    #[test]
    fn streamline_is_its_own_receipt_on_windows_outside_stable() {
        use crate::game::channel::Channel;
        let license = &*STREAMLINE;
        assert_eq!(
            license.receipt,
            Some(("streamline", "625db07d4bca5abc67d781c42af7e7fb0761f1b6"))
        );
        assert_eq!(
            license.source,
            Some("https://github.com/NVIDIA-RTX/Streamline/releases/tag/v2.14.16")
        );
        // NVIDIA's licence without its trailing empty lines, then Streamline's, and nothing else.
        let reflex = windows_1252(REFLEX);
        assert!(reflex.len() - reflex.trim_end().len() > 20);
        assert_eq!(
            license.document,
            format!(
                "{}\n\n{}",
                reflex.trim_end(),
                include_str!("../../assets/licenses/Streamline-MIT.txt")
            )
        );
        // A module key never reaches it: Streamline is not an upscaler.
        assert!(for_module("streamline", true).is_err());
        assert_eq!(vendor("streamline"), None);
        for (windows, channel, offered) in [
            (true, Channel::Nightly, true),
            (true, Channel::Main, true),
            (true, Channel::PullRequest, true),
            (true, Channel::Stable, false),
            (false, Channel::Nightly, false),
            (false, Channel::Stable, false),
        ] {
            assert_eq!(streamline_offered(windows, channel), offered);
        }
    }

    #[test]
    fn first_view_is_per_document_and_survives_restart_without_consent() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let nvidia = for_module("dlss", false)?;
        assert!(nvidia.first_view(root)?);
        assert!(!for_module("dlss", true)?.first_view(root)?);
        assert!(home::settings(root)?[nvidia.setting].is_null());
        assert!(for_module("fsr4", true)?.first_view(root)?);
        assert!(for_module("fsr4", false)?.first_view(root)?);
        assert!(!for_module("fsr4", false)?.first_view(root)?);
        let revised = License {
            document: "Updated terms",
            ..nvidia
        };
        assert!(revised.first_view(root)?);
        assert!(!revised.first_view(root)?);
        assert!(for_module("xess", false).is_err());
        Ok(())
    }
}
