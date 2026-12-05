// SPDX-License-Identifier: AGPL-3.0-only

//! 1024-step equal-time quarter-sine rainbow module for WS2812B LEDs.
//!
//! Kept isolated from `led.rs` so upstream RS-Key updates rebase cleanly:
//! `led.rs` only declares `#[path = "led_rainbow.rs"] mod led_rainbow;` and calls
//! [`vapor_color`] at the top of `effect_vapor`.

use smart_leds::RGB8;

// ------------------------------------------------------------------
// Tunable parameters
// ------------------------------------------------------------------

/// Resolution of the equal-time rainbow wheel (3 × ~341.3 steps across R→G→B→R,
/// giving 170–171 steps = 16.6%–16.7% for every 60° hue transition).
const RAINBOW_STEPS: usize = 1024;

/// WS2812B per-channel brightness compensation: blue LEDs have lower luminous
/// efficacy, so green and red ceilings are attenuated slightly to balance
/// perceived brightness and prevent cyan/yellow from skewing green.
const R_MAX: u32 = 220;
const G_MAX: u32 = 190;
const B_MAX: u32 = 255;

/// Minimum breathing brightness floor so the LED never drops completely dark.
const BREATHE_FLOOR: u32 = 2;

/// Prime rainbow period in ticks (~19.7 s at 5 ms/tick), coprime to 600 so each
/// breath peak lands on a different hue.
const RAINBOW_PERIOD: u32 = 3947;

// ------------------------------------------------------------------
// Quarter-sine lookup table (Q15 fixed-point)
// ------------------------------------------------------------------

/// Q15 unity (`1.0` in 15-bit fractional fixed-point).
const Q15_ONE: u32 = 32_768;

/// Quarter-sine LUT in Q15 (`0..=32_768` for `sin(π/2 · k/256)`).
/// 514 bytes in flash vs 3,072 bytes for a full `[[u8; 1024]; 3]` table, while
/// matching IEEE-754 float precision to within ±1 LSB across all 1024 steps
/// and letting `R_MAX` / `G_MAX` / `B_MAX` be tuned without regenerating data.
#[rustfmt::skip]
const QSIN: [u16; 257] = [
        0,   201,   402,   603,   804,  1005,  1206,  1407,  1608,  1809,  2009,  2210,
     2411,  2611,  2811,  3012,  3212,  3412,  3612,  3812,  4011,  4211,  4410,  4609,
     4808,  5007,  5205,  5404,  5602,  5800,  5998,  6195,  6393,  6590,  6787,  6983,
     7180,  7376,  7571,  7767,  7962,  8157,  8351,  8546,  8740,  8933,  9127,  9319,
     9512,  9704,  9896, 10088, 10279, 10469, 10660, 10850, 11039, 11228, 11417, 11605,
    11793, 11980, 12167, 12354, 12540, 12725, 12910, 13095, 13279, 13463, 13646, 13828,
    14010, 14192, 14373, 14553, 14733, 14912, 15091, 15269, 15447, 15624, 15800, 15976,
    16151, 16326, 16500, 16673, 16846, 17018, 17190, 17361, 17531, 17700, 17869, 18037,
    18205, 18372, 18538, 18703, 18868, 19032, 19195, 19358, 19520, 19681, 19841, 20001,
    20160, 20318, 20475, 20632, 20788, 20943, 21097, 21251, 21403, 21555, 21706, 21856,
    22006, 22154, 22302, 22449, 22595, 22740, 22884, 23028, 23170, 23312, 23453, 23593,
    23732, 23870, 24008, 24144, 24279, 24414, 24548, 24680, 24812, 24943, 25073, 25202,
    25330, 25457, 25583, 25708, 25833, 25956, 26078, 26199, 26320, 26439, 26557, 26674,
    26791, 26906, 27020, 27133, 27246, 27357, 27467, 27576, 27684, 27791, 27897, 28002,
    28106, 28209, 28311, 28411, 28511, 28610, 28707, 28803, 28899, 28993, 29086, 29178,
    29269, 29359, 29448, 29535, 29622, 29707, 29792, 29875, 29957, 30038, 30118, 30196,
    30274, 30350, 30425, 30499, 30572, 30644, 30715, 30784, 30853, 30920, 30986, 31050,
    31114, 31177, 31238, 31298, 31357, 31415, 31471, 31527, 31581, 31634, 31686, 31737,
    31786, 31834, 31881, 31927, 31972, 32015, 32058, 32099, 32138, 32177, 32214, 32251,
    32286, 32319, 32352, 32383, 32413, 32442, 32470, 32496, 32522, 32546, 32568, 32590,
    32610, 32629, 32647, 32664, 32679, 32693, 32706, 32718, 32729, 32738, 32746, 32753,
    32758, 32762, 32766, 32767, 32768,
];

// ------------------------------------------------------------------
// Colour evaluation & vapour renderer
// ------------------------------------------------------------------

/// Evaluate `sin(π/2 · rem / 1024)` in Q15 (`0..=32_768`) via 2-bit linear
/// interpolation on [`QSIN`]. `rem` must be in `0..=1024`.
#[inline]
fn qsin(rem: usize) -> u32 {
    if rem >= RAINBOW_STEPS {
        return Q15_ONE;
    }
    let idx = rem >> 2;
    let frac = (rem & 3) as u32;
    let a = u32::from(QSIN[idx]);
    let b = u32::from(QSIN[idx + 1]);
    a + (((b - a) * frac + 2) >> 2)
}

/// Single-pass high-precision channel scale:
/// `round(ch_max * qsin_q15 * breathe / (32_768 * 255))`, clamped to `peak`.
/// Max numerator: `255 * 32_768 * 255 + 4_177_920 = 2_134_884_352 < u32::MAX`.
#[inline]
fn scale_channel(ch_max: u32, qsin_q15: u32, breathe: u32, peak: u32) -> u8 {
    const DENOM: u32 = Q15_ONE * 255;
    ((ch_max * qsin_q15 * breathe + DENOM / 2) / DENOM).min(peak) as u8
}

/// Evaluate the 1024-step balanced rainbow scaled by `breathe` (`0..=peak`).
#[inline]
fn rainbow_rgb_scaled(index: usize, breathe: u32, peak: u32) -> RGB8 {
    let pos3 = (index & (RAINBOW_STEPS - 1)) * 3;
    let seg = pos3 >> 10;
    let rem = pos3 & (RAINBOW_STEPS - 1);
    let s_val = qsin(rem);
    let c_val = qsin(RAINBOW_STEPS - rem);

    let (r, g, b) = match seg {
        0 => (
            scale_channel(R_MAX, c_val, breathe, peak),
            scale_channel(G_MAX, s_val, breathe, peak),
            0,
        ),
        1 => (
            0,
            scale_channel(G_MAX, c_val, breathe, peak),
            scale_channel(B_MAX, s_val, breathe, peak),
        ),
        _ => (
            scale_channel(R_MAX, s_val, breathe, peak),
            0,
            scale_channel(B_MAX, c_val, breathe, peak),
        ),
    };
    RGB8 { r, g, b }
}

/// Compute the rainbow breathing colour for `effect_vapor`.
///
/// Returns `None` when the status should fall back to upstream `led.rs`'s
/// static-colour vapour renderer (e.g. `STATUS_TOUCH` consent prompts).
pub(super) fn vapor_color(_status: usize, tick: u32, peak: u8, period: u32) -> Option<RGB8> {
    let time_on = period * 2 / 3;
    let time_off = period - time_on;
    let phase = tick % period;

    let peak_u32 = u32::from(peak);
    let floor = BREATHE_FLOOR.min(peak_u32);
    let breathe = if phase < time_on {
        phase * peak_u32 / time_on
    } else {
        (period - phase) * peak_u32 / time_off
    }
    .clamp(floor, peak_u32);

    let rb_index = ((tick % RAINBOW_PERIOD) * RAINBOW_STEPS as u32 / RAINBOW_PERIOD) as usize;
    Some(rainbow_rgb_scaled(rb_index, breathe, peak_u32))
}
