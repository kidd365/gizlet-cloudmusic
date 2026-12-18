use std::collections::VecDeque;

#[derive(Default, Debug)]
pub struct Shuffle {
    upcoming: VecDeque<usize>,
    history: Vec<usize>,
    replay: Vec<usize>,
    size: usize,
}

impl Shuffle {
    fn fill(&mut self, current: usize, size: usize, initial: bool) {
        self.size = size;
        self.upcoming = (0..size)
            .filter(|index| !initial || *index != current)
            .collect();
        for index in (1..self.upcoming.len()).rev() {
            self.upcoming
                .swap(index, getrandom::u64().unwrap_or(0) as usize % (index + 1));
        }
        if self.upcoming.len() > 1 && self.upcoming.front() == Some(&current) {
            self.upcoming.swap(0, 1);
        }
    }

    pub fn peek(&mut self, current: usize, size: usize) -> usize {
        if self.size != size {
            *self = Self::default();
            self.fill(current, size, true);
        }
        if let Some(replay) = self.replay.last() {
            return *replay;
        }
        if self.upcoming.is_empty() {
            self.fill(current, size, false);
        }
        self.upcoming.front().copied().unwrap_or(current)
    }

    pub fn step(&mut self, current: usize, size: usize, previous: bool) -> usize {
        let next = self.peek(current, size);
        if previous {
            if let Some(prev) = self.history.pop() {
                self.replay.push(current);
                return prev;
            }
            return current;
        }
        self.history.push(current);
        if self.history.len() > size * 2 {
            self.history.drain(..size);
        }
        if self.replay.pop().is_none() {
            self.upcoming.pop_front();
        }
        next
    }

    pub fn insert(&mut self, index: usize, current: usize, size: usize, priority: bool) {
        self.peek(current, size);
        for item in self
            .upcoming
            .iter_mut()
            .chain(&mut self.history)
            .chain(&mut self.replay)
        {
            if *item >= index {
                *item += 1;
            }
        }
        self.size += 1;
        if priority {
            self.replay.push(index);
        } else {
            self.upcoming.push_back(index);
        }
    }
}

pub fn move_item<T>(tracks: &mut [T], current: &mut usize, from: usize, delta: i8) {
    let to = from.saturating_add_signed(delta as isize);
    if from >= tracks.len() || to >= tracks.len() {
        return;
    }
    tracks.swap(from, to);
    if *current == from {
        *current = to;
    } else if *current == to {
        *current = from;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whole_round_history_insert_and_media_boundary() {
        let mut shuffle = Shuffle::default();
        let mut current = 0;
        for round in 0..3 {
            let mut seen = std::collections::HashSet::new();
            if round == 0 {
                seen.insert(current);
            }
            while seen.len() < 201 {
                let next = shuffle.step(current, 201, false);
                assert!(seen.insert(next));
                assert_eq!(shuffle.step(next, 201, true), current);
                assert_eq!(shuffle.step(current, 201, false), next);
                current = next;
            }
        }
        shuffle.insert(0, current, 201, true);
        assert_eq!(shuffle.step(current + 1, 202, false), 0);
        let mut tracks = (0..201).collect::<Vec<_>>();
        current = 199;
        move_item(&mut tracks, &mut current, 199, 1);
        assert_eq!((current, tracks[current]), (200, 199));
        assert_eq!(tracks.len(), 201);
    }
}
