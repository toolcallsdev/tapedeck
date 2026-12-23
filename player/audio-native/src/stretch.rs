//! Plays speech faster or slower with its pitch kept (WSOLA): the sound is cut in short pieces that are laid over each
//! other closer together or further apart, each one moved a little to where its waveform fits the one before.

/// How far the output moves per piece. Two pieces overlap at any time, so one is twice this long.
const HOP_SECS: f64 = 0.010;
/// How far a piece may be moved to fit: together a little over one period of the deepest voice.
const RANGE_SECS: f64 = 0.012;

pub struct Stretcher {
    /// Stereo frames, interleaved. What was played and can't be needed any more is dropped.
    buf: Vec<f32>,
    rate: f64,
    pub speed: f64,
    hop: usize,
    range: usize,
    /// The frame that follows the last piece in the recording: playing on from here is always seamless.
    next: usize,
    /// Where the next piece should come from at this speed.
    at: f64,
    fade: Vec<f32>,
}

impl Stretcher {
    pub fn new(rate: u32, speed: f64) -> Self {
        let rate = f64::from(rate);
        let hop = (rate * HOP_SECS) as usize;
        let fade = (0..hop).map(|i| (0.5 - 0.5 * (std::f64::consts::PI * (i as f64 + 0.5) / hop as f64).cos()) as f32);
        Self {
            buf: Vec::new(),
            rate,
            speed,
            hop,
            range: (rate * RANGE_SECS) as usize,
            next: 0,
            at: 0.0,
            fade: fade.collect(),
        }
    }

    pub fn reset(&mut self) {
        self.buf.clear();
        self.next = 0;
        self.at = 0.0;
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.buf.extend_from_slice(input);
        loop {
            let target = self.at.round() as usize;
            if self.buf.len() / 2 < (target + self.range).max(self.next) + self.hop {
                return;
            }
            let from = self.best_fit(target);
            for i in 0..self.hop {
                let w = self.fade[i];
                for c in 0..2 {
                    out.push(self.buf[(self.next + i) * 2 + c] * (1.0 - w) + self.buf[(from + i) * 2 + c] * w);
                }
            }
            self.next = from + self.hop;
            self.at += self.speed * self.hop as f64;
            let old = self.next.min((self.at as usize).saturating_sub(self.range)).min(self.buf.len() / 2);
            self.buf.drain(..old * 2);
            self.next -= old;
            self.at -= old as f64;
        }
    }

    /// The rest, at the speed it was recorded: the file ends, or the speed is 1 again. Returns how many seconds of the
    /// recording it starts after where this speed would have been.
    pub fn finish(&mut self, out: &mut Vec<f32>) -> f64 {
        out.extend_from_slice(self.buf.get(self.next * 2..).unwrap_or_default());
        let off = (self.next as f64 - self.at) / self.rate;
        self.reset();
        off
    }

    /// The start within `range` of `target` whose sound is most like what would have come next.
    fn best_fit(&self, target: usize) -> usize {
        // Roughly at a quarter of the rate first (a voice's shape is all below 5 kHz), then to the frame.
        let coarse = (self.rate / 11_000.0).max(1.0) as usize;
        let near = self.search(target, self.range, coarse);
        self.search(near, coarse, 1).min(target + self.range)
    }

    fn search(&self, middle: usize, range: usize, step: usize) -> usize {
        let low = middle.saturating_sub(range);
        let mono = |from: usize, n: usize| -> Vec<f32> {
            self.buf[from * 2..].chunks_exact(step * 2).take(n).map(|c| c.iter().sum()).collect()
        };
        let (len, tries) = (self.hop / step, (middle + range - low) / step + 1);
        let (want, have) = (mono(self.next, len), mono(low, len + tries - 1));
        // The middle wins unless another is really better (silence, noise).
        let (mut best, mut best_score) = (middle, f32::MIN);
        let order = std::iter::once((middle - low) / step).chain(0..tries);
        for k in order {
            let Some(piece) = have.get(k..k + len) else { continue };
            let (mut dot, mut power) = (0.0, 1e-9);
            for (a, b) in want.iter().zip(piece) {
                dot += a * b;
                power += b * b;
            }
            let score = dot / power.sqrt();
            if score > best_score + 1e-6 {
                (best, best_score) = (low + k * step, score);
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice-like sound: a deep tone with overtones, left and right different.
    fn voice(secs: f64, rate: u32) -> Vec<f32> {
        (0..(secs * f64::from(rate)) as usize)
            .flat_map(|i| {
                let t = i as f64 / f64::from(rate) * std::f64::consts::TAU * 110.0;
                let v = 0.3 * t.sin() + 0.2 * (2.0 * t).sin() + 0.1 * (5.0 * t).sin();
                [v as f32, (v * 0.5) as f32]
            })
            .collect()
    }

    fn left(s: &[f32]) -> Vec<f32> {
        s.iter().step_by(2).copied().collect()
    }

    /// Times per second the sound rises through zero, over its strongest period: the pitch.
    fn pitch(s: &[f32], rate: u32) -> f64 {
        let best = (rate as usize / 200..rate as usize / 60)
            .max_by(|&a, &b| {
                let fit = |lag: usize| s.iter().zip(&s[lag..]).take(20_000).map(|(x, y)| f64::from(x * y)).sum::<f64>();
                fit(a).total_cmp(&fit(b))
            })
            .unwrap();
        f64::from(rate) / best as f64
    }

    #[test]
    fn faster_and_slower_keep_the_pitch_and_the_level_without_clicks() {
        for rate in [22_050, 44_100] {
            let input = voice(4.0, rate);
            let step = |s: &[f32]| s.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            let loud = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
            let (max_step, level) = (step(&left(&input)), loud(&left(&input)));
            for speed in [0.8, 1.2, 1.5, 1.75, 2.0] {
                let mut s = Stretcher::new(rate, speed);
                let mut out = Vec::new();
                // In the pieces a decoder hands over.
                for packet in input.chunks(2 * 1024) {
                    s.process(packet, &mut out);
                }
                s.finish(&mut out);
                let l = left(&out);
                let secs = l.len() as f64 / f64::from(rate);
                assert!((secs - 4.0 / speed).abs() < 0.06, "{speed}x lasts {secs}");
                let p = pitch(&l, rate);
                assert!((p - 110.0).abs() < 2.0, "{speed}x at {rate}: pitch {p}");
                assert!(step(&l) < max_step * 1.3, "{speed}x at {rate} clicks: {} against {max_step}", step(&l));
                for piece in l.chunks_exact(rate as usize / 20) {
                    assert!((loud(piece) / level - 1.0).abs() < 0.2, "{speed}x at {rate}: level {}", loud(piece));
                }
                assert!(out.chunks(2).all(|f| (f[1] - f[0] * 0.5).abs() < 1e-3), "left and right moved apart");
            }
        }
    }

    #[test]
    fn a_new_speed_and_going_back_to_normal_join_up() {
        let input = voice(3.0, 44_100);
        let max_step = left(&input).windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        let mut s = Stretcher::new(44_100, 1.2);
        let mut out = input[..44_100].to_vec();
        for (i, packet) in input[44_100..176_400].chunks(2048).enumerate() {
            s.speed = if i < 30 { 1.2 } else { 2.0 };
            s.process(packet, &mut out);
        }
        let off = s.finish(&mut out);
        assert!(off.abs() < 0.013, "{off}");
        out.extend_from_slice(&input[176_400..]);
        let worst = left(&out).windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < max_step * 1.3, "clicks: {worst} against {max_step}");
    }

    #[test]
    fn silence_and_tiny_pieces_are_fine() {
        let mut s = Stretcher::new(44_100, 1.5);
        let mut out = Vec::new();
        for _ in 0..44_100 {
            s.process(&[0.0, 0.0], &mut out);
        }
        s.finish(&mut out);
        assert!(out.iter().all(|&x| x == 0.0));
        assert!((out.len() as f64 / 2.0 / 44_100.0 - 1.0 / 1.5).abs() < 0.06);
        assert_eq!(Stretcher::new(44_100, 2.0).finish(&mut Vec::new()), 0.0);
    }
}
