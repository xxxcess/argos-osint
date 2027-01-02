//! Small causal decoder trained by tools/pattern-captions/train.py.
//! Only the three categorical tokens enter inference. Cache verified word slots,
//! never a source identifier, label, number, user action or rendered sentence.

use std::sync::OnceLock;

const WIDTH: usize = 16;
const STEPS: usize = 20;
const SQUARE: usize = WIDTH * WIDTH;
const BLOCK: usize = 8 * SQUARE;
const LESSONS: &str = include_str!("lessons.txt");
const CHECKPOINT: &[u8] = include_bytes!("model.bin");

type Vector = [f32; WIDTH];
type Words = Vec<&'static str>;

struct Lesson {
    key: &'static str,
    expected: &'static str,
    verified: OnceLock<Option<Words>>,
}

struct Decoder {
    vocab: Words,
    lessons: Vec<Lesson>,
    weights: Vec<f32>,
}

fn project<const N: usize>(input: &[f32], weights: &[f32]) -> [f32; N] {
    let mut result = [0.; N];
    for (value, row) in input.iter().zip(weights.chunks_exact(N)) {
        for (out, weight) in result.iter_mut().zip(row) {
            *out += value * weight;
        }
    }
    result
}

fn normalize(x: Vector) -> Vector {
    let mean = x.iter().map(|v| v * v).sum::<f32>() / WIDTH as f32;
    let scale = (mean + 1e-5).sqrt();
    x.map(|v| v / scale)
}

// Repeated blocks reuse their matrices, but each depth owns its own causal history.
#[derive(Default)]
struct History {
    pairs: Vec<(Vector, Vector)>,
}

impl History {
    fn step(&mut self, x: Vector, w: &[f32]) -> Vector {
        let input = normalize(x);
        let query: Vector = project(&input, w);
        let key = project(&input, &w[SQUARE..]);
        let value = project(&input, &w[2 * SQUARE..]);
        self.pairs.push((key, value));

        let mut scores = [0.; STEPS];
        let scores = &mut scores[..self.pairs.len()];
        for (score, (key, _)) in scores.iter_mut().zip(&self.pairs) {
            let dot: f32 = query.iter().zip(key).map(|(q, k)| q * k).sum();
            *score = dot / (WIDTH as f32).sqrt();
        }
        let peak = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        for s in scores.iter_mut() {
            *s = (*s - peak).exp();
        }
        let total: f32 = scores.iter().sum();
        let mut mixed = [0.; WIDTH];
        for (score, (_, value)) in scores.iter().zip(&self.pairs) {
            for (out, v) in mixed.iter_mut().zip(value) {
                *out += score / total * v;
            }
        }

        let attention: Vector = project(&mixed, &w[3 * SQUARE..]);
        let h = std::array::from_fn(|i| x[i] + attention[i]);
        let hidden: [f32; 2 * WIDTH] = project(&normalize(h), &w[4 * SQUARE..]);
        let result: Vector = project(&hidden.map(f32::tanh), &w[6 * SQUARE..]);
        std::array::from_fn(|i| h[i] + result[i])
    }
}

impl Decoder {
    fn load(bytes: &[u8]) -> Option<Self> {
        let mut vocab = vec!["PAD", "STOP", "say"];
        let mut lessons = Vec::new();
        for line in LESSONS.lines() {
            let (key, expected) = line.split_once('|')?;
            for token in key.split_whitespace().chain(expected.split_whitespace()) {
                if !vocab.contains(&token) {
                    vocab.push(token);
                }
            }
            lessons.push(Lesson {
                key,
                expected,
                verified: OnceLock::new(),
            });
        }
        let count = (2 * vocab.len() + STEPS) * WIDTH + 3 * BLOCK;
        if bytes.len() != count * 4 {
            return None;
        }
        let mut weights = Vec::with_capacity(count);
        for chunk in bytes.chunks_exact(4) {
            let w = f32::from_le_bytes(chunk.try_into().ok()?);
            if !w.is_finite() {
                return None;
            }
            weights.push(w);
        }
        Some(Self {
            vocab,
            lessons,
            weights,
        })
    }

    fn decode(&self, lesson: &Lesson) -> Option<Words> {
        let size = self.vocab.len();
        let w = &self.weights;
        let start = size * WIDTH;
        let layers = &w[start + STEPS * WIDTH..];
        let head = &layers[3 * BLOCK..];
        let mut history: [History; 5] = std::array::from_fn(|_| History::default());
        let mut prompt = lesson.key.split_whitespace().chain(["say"]).peekable();
        let mut generated = Words::new();
        let mut next = 0;
        for position in 0..STEPS {
            if let Some(word) = prompt.next() {
                next = self.vocab.iter().position(|v| v == &word)?;
            }
            let word = next * WIDTH;
            let pos = start + position * WIDTH;
            let input = std::array::from_fn(|i| w[word + i] + w[pos + i]);
            let anchor = history[0].step(input, layers);
            let mut x = anchor;
            for (pass, cache) in history[1..4].iter_mut().enumerate() {
                if pass > 0 {
                    x = std::array::from_fn(|i| (x[i] + anchor[i]) * 0.5);
                }
                x = cache.step(x, &layers[BLOCK..]);
            }
            let last = history[4].step(x, &layers[2 * BLOCK..]);
            if prompt.peek().is_some() {
                continue;
            }
            let output = normalize(last);
            let mut best = f32::NEG_INFINITY;
            for token in 0..size {
                let logits = |i: usize| output[i] * head[i * size + token];
                let score: f32 = (0..WIDTH).map(logits).sum();
                if !score.is_finite() {
                    return None;
                }
                if score > best {
                    next = token;
                    best = score;
                }
            }
            if self.vocab[next] == "STOP" {
                return (generated.join(" ") == lesson.expected).then_some(generated);
            }
            generated.push(self.vocab[next]);
        }
        None
    }
}

pub(super) fn words(key: &str) -> Option<&'static [&'static str]> {
    static MODEL: OnceLock<Option<Decoder>> = OnceLock::new();
    let model = MODEL.get_or_init(|| Decoder::load(CHECKPOINT)).as_ref()?;
    let lesson = model.lessons.iter().find(|l| l.key == key)?;
    let verified = lesson.verified.get_or_init(|| model.decode(lesson));
    verified.as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_every_caption_including_stop_and_rejects_bad_inputs() {
        for line in LESSONS.lines() {
            let (key, expected) = line.split_once('|').unwrap();
            assert_eq!(words(key).unwrap().join(" "), expected);
        }
        assert!(words("unknown").is_none());
        assert!(Decoder::load(&CHECKPOINT[1..]).is_none());
        let broken = Decoder::load(&vec![0; CHECKPOINT.len()]).unwrap();
        assert!(broken.decode(&broken.lessons[0]).is_none());
    }
}
