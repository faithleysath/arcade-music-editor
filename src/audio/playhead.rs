use cpal::{OutputStreamTimestamp, StreamInstant};
use crossbeam_queue::ArrayQueue;
use std::{collections::VecDeque, sync::Mutex};

/// Source frames for which samples have been queued, with their device playback times.
/// Several buffers can be waiting for the DAC, including buffers mixed at an old speed.
#[derive(Clone, Copy)]
struct Block {
    at: StreamInstant,
    first: f64,
    end: f64,
    frames_per_sec: f64,
}

pub(super) struct Playhead {
    origin: f64,
    pending: ArrayQueue<Block>,
    // Only readers take this lock. The callback publishes through the preallocated queue.
    blocks: Mutex<VecDeque<Block>>,
}

impl Playhead {
    pub fn new(origin: f64) -> Self {
        Self {
            origin,
            pending: ArrayQueue::new(128),
            blocks: Mutex::new(VecDeque::new()),
        }
    }

    pub fn queue(&self, stamp: OutputStreamTimestamp, first: f64, end: f64, frames_per_sec: f64) {
        self.pending.force_push(Block {
            at: stamp.playback,
            first,
            end,
            frames_per_sec,
        });
    }

    /// The second value is song frames elapsed past the final audible sample.
    pub fn position(&self, now: StreamInstant, finished: bool, mixed: f64) -> (f64, Option<f64>) {
        let mut blocks = self.blocks.lock().unwrap();
        while let Some(b) = self.pending.pop() {
            blocks.push_back(b);
        }
        while blocks.get(1).is_some_and(|b| b.at <= now) {
            blocks.pop_front();
        }
        let Some(block) = blocks.front().filter(|b| b.at <= now) else {
            return (self.origin, None);
        };
        let frame = block.first + now.duration_since(block.at).as_secs_f64() * block.frames_per_sec;
        let tail = (finished && block.end == mixed && frame >= mixed).then_some(frame - mixed);
        (frame.min(block.end), tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn follows_audible_buffers_including_speed_changes_and_final_drain() {
        let head = Playhead::new(50.0);
        let ms = StreamInstant::from_millis;
        for (callback, playback, first, end, rate) in
            [(0, 40, 50., 70., 1000.), (20, 60, 70., 80., 500.)]
        {
            head.queue(
                OutputStreamTimestamp {
                    callback: ms(callback),
                    playback: ms(playback),
                },
                first,
                end,
                rate,
            );
        }
        let at = |t| head.position(ms(t), true, 80.0);
        assert_eq!(at(30), (50., None));
        assert_eq!(at(51), (61., None));
        assert_eq!(at(59), (69., None));
        assert_eq!(at(64), (72., None));
        assert_eq!(at(90), (80., Some(5.)));
    }
}
