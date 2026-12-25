//! A view's final colour steps and its target's blend parameters, as data
//! ([ADR-0186](../../../docs/adr/0186-yuna-colour-made-at-m2-7a-descriptions-and-the-final-steps-shape.md)).
//!
//! The steps are a closed list in the fixed order of ADR-0082 item 5: night light, filters,
//! dimming, the display profile, the encoding; each present or absent. Gains act on encoded
//! values; a filter, a profile and an encoding decode first
//! ([ADR-0213](../../../docs/adr/0213-colours-joined-as-applications-author-them-computed-in-light-the-panel-once-at-the-end.md)).
//! Nothing here applies a step: the renderer's shaders (M2.8b) read these values, and Stage 5 fills
//! them. Each value with a range is checked when it is made, so that a step holds no NaN and no
//! gain past its range.

use crate::description::{Chromaticities, Luminances, NamedPrimaries, TransferFunction};

/// A gain on each of red, green and blue, from 0 to 1, applied to encoded values: night light
/// lowers green and blue.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelGains([f32; 3]);

impl ChannelGains {
    /// The gains, if each is finite and from 0 to 1.
    pub fn new(gains: [f32; 3]) -> Option<ChannelGains> {
        gains
            .iter()
            .all(|gain| (0.0..=1.0).contains(gain))
            .then_some(ChannelGains(gains))
    }

    /// Red's, green's and blue's gains.
    pub fn get(self) -> [f32; 3] {
        self.0
    }
}

/// One gain from 0 to 1 on every channel, applied to encoded values: dimming.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gain(f32);

impl Gain {
    /// The gain, if finite and from 0 to 1.
    pub fn new(gain: f32) -> Option<Gain> {
        (0.0..=1.0).contains(&gain).then_some(Gain(gain))
    }

    /// Its value.
    pub fn get(self) -> f32 {
        self.0
    }
}

/// An affine map of three channels: each output channel is a row's first three numbers times
/// red, green and blue, plus its fourth. A constant term makes inversion (1 − x) one filter, a
/// common accessibility filter that a 3 × 3 matrix cannot hold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AffineFilter([[f32; 4]; 3]);

impl AffineFilter {
    /// Each channel as it was.
    pub const IDENTITY: AffineFilter = AffineFilter([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);

    /// Each channel inverted: 1 − x.
    pub const INVERSION: AffineFilter = AffineFilter([
        [-1.0, 0.0, 0.0, 1.0],
        [0.0, -1.0, 0.0, 1.0],
        [0.0, 0.0, -1.0, 1.0],
    ]);

    /// The filter of `rows`, red's, green's and blue's, if every number is finite.
    pub fn new(rows: [[f32; 4]; 3]) -> Option<AffineFilter> {
        rows.iter()
            .flatten()
            .all(|value| value.is_finite())
            .then_some(AffineFilter(rows))
    }

    /// Its rows: red's, green's and blue's, each three factors and a constant.
    pub fn rows(self) -> [[f32; 4]; 3] {
        self.0
    }
}

/// A display profile, by reference: the profile itself, its curves and tables, is Stage 5's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProfileId(pub u32);

/// A view's final steps, applied after blending, in this order, each present or absent
/// (ADR-0082 item 5).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FinalSteps {
    /// Night light: a gain per channel on encoded values.
    pub night_light: Option<ChannelGains>,
    /// The filters, one affine map of the three channels.
    pub filter: Option<AffineFilter>,
    /// Dimming: one gain on encoded values.
    pub dimming: Option<Gain>,
    /// The display's profile.
    pub display_profile: Option<ProfileId>,
    /// The encoding the target expects, a transfer function of its description.
    pub encoding: Option<TransferFunction>,
}

impl FinalSteps {
    /// No step: the blended image is the output's.
    pub const NONE: FinalSteps = FinalSteps {
        night_light: None,
        filter: None,
        dimming: None,
        display_profile: None,
        encoding: None,
    };
}

/// The format of the image a view blends into: its precision per channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlendFormat {
    /// 8 bits per channel, unsigned and normalised.
    Unorm8,
    /// 10 bits per colour channel, unsigned and normalised: the same memory as 8 bits.
    Unorm10,
    /// 16-bit floats per channel: HDR's intermediate image, with headroom above 1 and wide gamut
    /// below 0.
    Float16,
}

impl BlendFormat {
    /// The format's own alpha bits.
    fn alpha_bits(self) -> u8 {
        match self {
            BlendFormat::Unorm8 => 8,
            BlendFormat::Unorm10 => 2,
            BlendFormat::Float16 => 16,
        }
    }
}

/// What a view blends into (ADR-0213): the primaries and the curve its values are encoded with,
/// the light its 1.0 stands for, the image's format and its alpha bits. Planes at Stage 4 and
/// colour at Stage 5 change these values, not the scene. An underlay needs 8 alpha bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlendTarget {
    primaries: Chromaticities,
    curve: TransferFunction,
    white: u32,
    format: BlendFormat,
    alpha_bits: u8,
}

impl BlendTarget {
    /// A target of `primaries`, encoded by `curve`, whose 1.0 is `white` cd/m², of `format` and
    /// `alpha_bits`; none if the white is no light, or if the format carries another count of alpha
    /// bits: it carries none, or its own (8, 2 or 16).
    pub fn new(
        primaries: Chromaticities,
        curve: TransferFunction,
        white: u32,
        format: BlendFormat,
        alpha_bits: u8,
    ) -> Option<Self> {
        let carried = alpha_bits == 0 || alpha_bits == format.alpha_bits();
        (white > 0 && carried).then_some(BlendTarget {
            primaries,
            curve,
            white,
            format,
            alpha_bits,
        })
    }

    /// What an SDR view blends into: BT.709's primaries, sRGB's too, in gamma 2.2, 1.0 being sRGB's
    /// white, 80 cd/m², with the format's own alpha bits.
    pub fn sdr(format: BlendFormat) -> BlendTarget {
        BlendTarget {
            primaries: NamedPrimaries::Srgb.chromaticities(),
            curve: TransferFunction::Gamma22,
            white: Luminances::SRGB.reference,
            format,
            alpha_bits: format.alpha_bits(),
        }
    }

    /// The primaries colours are blended in.
    pub fn primaries(&self) -> Chromaticities {
        self.primaries
    }

    /// The curve the blended values are encoded with.
    pub fn curve(&self) -> TransferFunction {
        self.curve
    }

    /// The luminance 1.0 stands for, in cd/m². Values above it, in floats, are brighter.
    pub fn white(&self) -> u32 {
        self.white
    }

    /// The format of the image blended into.
    pub fn format(&self) -> BlendFormat {
        self.format
    }

    /// Its alpha bits.
    pub fn alpha_bits(&self) -> u8 {
        self.alpha_bits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gain_outside_0_to_1_or_not_a_number_is_refused() {
        for bad in [-0.1, 1.1, f32::NAN, f32::INFINITY] {
            assert_eq!(Gain::new(bad), None);
            assert_eq!(ChannelGains::new([1.0, bad, 1.0]), None);
        }
        assert_eq!(Gain::new(0.5).map(Gain::get), Some(0.5));
        assert_eq!(
            ChannelGains::new([1.0, 0.8, 0.6]).map(ChannelGains::get),
            Some([1.0, 0.8, 0.6])
        );
    }

    #[test]
    fn inversion_is_one_affine_filter_and_a_filter_holds_only_finite_numbers() {
        let invert = |rgb: [f32; 3]| {
            AffineFilter::INVERSION
                .rows()
                .map(|row| row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2] + row[3])
        };
        assert_eq!(invert([0.0, 0.25, 1.0]), [1.0, 0.75, 0.0]);
        let mut rows = AffineFilter::IDENTITY.rows();
        assert_eq!(AffineFilter::new(rows), Some(AffineFilter::IDENTITY));
        rows[1][3] = f32::NAN;
        assert_eq!(AffineFilter::new(rows), None);
    }

    #[test]
    fn no_step_is_the_default() {
        assert_eq!(FinalSteps::default(), FinalSteps::NONE);
    }

    #[test]
    fn a_target_carries_no_alpha_or_its_formats_own_bits() {
        let of = |format, bits| {
            let primaries = NamedPrimaries::Bt2020.chromaticities();
            BlendTarget::new(primaries, TransferFunction::Gamma22, 203, format, bits)
        };
        for (format, bits) in [
            (BlendFormat::Unorm8, 8),
            (BlendFormat::Unorm10, 2),
            (BlendFormat::Float16, 16),
        ] {
            assert!(of(format, 0).is_some());
            let target = of(format, bits).expect("its own bits");
            assert_eq!((target.format(), target.alpha_bits()), (format, bits));
            assert_eq!(BlendTarget::sdr(format).alpha_bits(), bits);
            assert!(of(format, bits + 1).is_none());
        }
        assert!(of(BlendFormat::Unorm10, 8).is_none());
    }

    #[test]
    fn a_target_says_its_curve_and_the_light_of_1() {
        let target = BlendTarget::sdr(BlendFormat::Unorm8);
        assert_eq!(target.primaries(), NamedPrimaries::Srgb.chromaticities());
        assert_eq!(
            (target.curve(), target.white()),
            (TransferFunction::Gamma22, 80)
        );
        let of = |curve, white| {
            BlendTarget::new(target.primaries(), curve, white, BlendFormat::Float16, 16)
        };
        let light = of(TransferFunction::ExtLinear, 203).expect("a target in light");
        assert_eq!(
            (light.curve(), light.white()),
            (TransferFunction::ExtLinear, 203)
        );
        assert_eq!(of(TransferFunction::ExtLinear, 0), None, "no light");
    }
}
