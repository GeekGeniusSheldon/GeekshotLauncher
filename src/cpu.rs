//! Whether this PC's processor runs Longshot's prebuilt versions. Stable, nightly and earlier releases are built for
//! x86-64-v3 (AVX2, FMA, BMI1/BMI2, MOVBE, LZCNT, F16C); a version built from source (main, a pull request) is
//! compiled on the player's PC for their own processor and runs on any x86-64. The launcher itself stays built for
//! plain x86-64, so this check runs on every PC: it reads the features with `cpuid` at run time.

use std::sync::OnceLock;

/// The x86-64-v3 features the prebuilt versions need, by the names players and CPU-Z see.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Features {
    pub avx2: bool,
    pub fma: bool,
    pub bmi1: bool,
    pub bmi2: bool,
    pub movbe: bool,
    pub lzcnt: bool,
    pub f16c: bool,
    /// The OS saves the AVX registers (OSXSAVE, and XGETBV's XMM and YMM state bits).
    pub os_avx: bool,
}

impl Features {
    /// Every feature, as a processor with x86-64-v3 has them.
    #[cfg(test)]
    pub const V3: Self = Self {
        avx2: true,
        fma: true,
        bmi1: true,
        bmi2: true,
        movbe: true,
        lzcnt: true,
        f16c: true,
        os_avx: true,
    };

    /// What is missing for the prebuilt versions, by name; empty when they run. AVX2 the OS does not enable counts as
    /// missing AVX2.
    pub fn missing(&self) -> Vec<&'static str> {
        [
            (self.avx2 && self.os_avx, "AVX2"),
            (self.fma && self.os_avx, "FMA"),
            (self.bmi1, "BMI1"),
            (self.bmi2, "BMI2"),
            (self.movbe, "MOVBE"),
            (self.lzcnt, "LZCNT"),
            (self.f16c && self.os_avx, "F16C"),
        ]
        .into_iter()
        .filter(|(has, _)| !has)
        .map(|(_, name)| name)
        .collect()
    }

    pub fn runs_prebuilt(&self) -> bool {
        self.missing().is_empty()
    }
}

#[cfg(target_arch = "x86_64")]
fn detect() -> Features {
    use std::arch::x86_64::{__cpuid, __cpuid_count, _xgetbv};
    // cpuid is safe on every x86-64 processor; leaves above the reported maximum are not read.
    let max = __cpuid(0).eax;
    let ext_max = __cpuid(0x8000_0000).eax;
    let leaf1 = __cpuid(1);
    let leaf7 = if max >= 7 { __cpuid_count(7, 0).ebx } else { 0 };
    let ext1 = if ext_max >= 0x8000_0001 {
        __cpuid(0x8000_0001).ecx
    } else {
        0
    };
    let bit = |reg: u32, n: u32| reg & (1 << n) != 0;
    let osxsave = bit(leaf1.ecx, 27);
    let avx = bit(leaf1.ecx, 28);
    // SAFETY: xgetbv is only run when OSXSAVE says the OS enabled it.
    let os_avx = osxsave && avx && unsafe { _xgetbv(0) } & 0b110 == 0b110;
    Features {
        avx2: bit(leaf7, 5),
        fma: bit(leaf1.ecx, 12),
        bmi1: bit(leaf7, 3),
        bmi2: bit(leaf7, 8),
        movbe: bit(leaf1.ecx, 22),
        lzcnt: bit(ext1, 5),
        f16c: bit(leaf1.ecx, 29),
        os_avx,
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn detect() -> Features {
    // Longshot has x86-64 builds only; other processors are not told they can build from source.
    Features::default()
}

/// This PC's features, read once. `LONGSHOT_LAUNCHER_FAKE_OLD_CPU=1` reports a processor without AVX2, FMA or BMI2,
/// to see the launcher as such a PC does.
pub fn this_pc() -> Features {
    static FEATURES: OnceLock<Features> = OnceLock::new();
    *FEATURES.get_or_init(|| {
        if std::env::var_os("LONGSHOT_LAUNCHER_FAKE_OLD_CPU").is_some_and(|v| v == "1") {
            Features {
                avx2: false,
                fma: false,
                bmi2: false,
                ..detect()
            }
        } else {
            detect()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_v3_processor_runs_prebuilt_versions() {
        assert!(Features::V3.runs_prebuilt());
    }

    #[test]
    fn missing_features_are_named_and_avx_off_in_the_os_counts() {
        let old = Features {
            avx2: false,
            bmi2: false,
            ..Features::V3
        };
        assert_eq!(old.missing(), ["AVX2", "BMI2"]);
        let no_os = Features {
            os_avx: false,
            ..Features::V3
        };
        assert_eq!(no_os.missing(), ["AVX2", "FMA", "F16C"]);
        assert!(!Features::default().runs_prebuilt());
    }
}
