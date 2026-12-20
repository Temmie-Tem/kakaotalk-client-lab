//! Offline model for local delivery decisions. All identifiers are synthetic.
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64 as Id;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum State {
    Attempted,
    Unknown,
    Rejected,
    Accepted(Id),
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Observation {
    Timeout,
    Refusal,
    Accepted(Id),
}

#[derive(Debug, Default, Clone)]
pub struct Room {
    attempts: BTreeMap<Id, State>,
    messages: BTreeSet<Id>,
    owners: BTreeMap<Id, Id>,
}

impl Room {
    /// A local event may be dispatched once within this model's lifetime.
    pub fn begin(&mut self, local: Id) -> bool {
        use std::collections::btree_map::Entry;
        if let Entry::Vacant(entry) = self.attempts.entry(local) {
            entry.insert(State::Attempted);
            return true;
        }
        false
    }

    pub fn incoming(&mut self, remote: Id) -> bool {
        self.messages.insert(remote)
    }

    pub fn resolve(&mut self, local: Id, result: Observation) -> Result<(), &'static str> {
        let state = self.attempts.get_mut(&local).ok_or("missing local event")?;
        match (*state, result) {
            (State::Accepted(a), Observation::Accepted(b)) if a == b => (),
            (State::Rejected, Observation::Refusal) => (),
            (State::Rejected | State::Accepted(_), Observation::Timeout) => (),
            (State::Rejected | State::Accepted(_), _) => return Err("conflicting result"),
            (_, Observation::Timeout) => *state = State::Unknown,
            (_, Observation::Refusal) => *state = State::Rejected,
            (_, Observation::Accepted(remote)) => {
                if self.owners.get(&remote).is_some_and(|&id| id != local) {
                    return Err("another local event owns that ID");
                }
                self.messages.insert(remote);
                self.owners.insert(remote, local);
                *state = State::Accepted(remote);
            }
        }
        Ok(())
    }

    pub fn state(&self, local: Id) -> Option<State> {
        self.attempts.get(&local).copied()
    }

    pub fn remote_count(&self) -> usize {
        self.messages.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Observation::*;
    fn id(n: u64) -> Id { Id::new(n).unwrap() }

    #[test]
    fn late_response_and_echo_orders() {
        let local = id(1);
        let remote = id((1u64 << 53) + 1);
        let cases = [Some(Timeout), Some(Accepted(remote)), None];
        let mut tested = 0;
        for i in 0..3 {
            for j in 0..3 {
                if i == j { continue; }
                let mut room = Room::default();
                assert!(room.begin(local));
                for n in [i, j, 3-i-j] {
                    let event = cases[n];
                    if let Some(result) = event {
                        room.resolve(local, result).unwrap();
                    } else {
                        room.incoming(remote);
                    }
                    assert!(!room.begin(local));
                }
                assert_eq!(room.state(local), Some(State::Accepted(remote)));
                assert_eq!(room.remote_count(), 1);
                tested += 1;
            }
        }
        assert_eq!(tested, 6);
    }

    #[test]
    fn no_guess_without_confirmation() {
        let mut room = Room::default();
        assert!(room.begin(id(1)));
        room.resolve(id(1), Timeout).unwrap();
        room.incoming(id(10));
        assert_eq!(room.state(id(1)), Some(State::Unknown));
        assert!(!room.begin(id(1)));
    }

    #[test]
    fn a_refusal_is_not_a_timeout() {
        let mut room = Room::default();
        assert!(room.begin(id(1)));
        room.resolve(id(1), Refusal).unwrap();
        room.resolve(id(1), Timeout).unwrap();
        assert!(room.resolve(id(1), Accepted(id(91))).is_err());
        assert_eq!(room.remote_count(), 0);
        assert_eq!(room.state(id(1)), Some(State::Rejected));
    }

    #[test]
    fn independent_rooms_and_local_ids() {
        for mut room in [Room::default(), Room::default()] {
            for n in 1..=2 {
                assert!(room.begin(id(n)));
                room.resolve(id(n), Accepted(id(n+10))).unwrap();
                assert!(!room.incoming(id(n+10)));
            }
            assert_eq!(room.remote_count(), 2);
        }
    }

    #[test]
    fn contradictory_ids_leave_first_mapping_intact() {
        let mut room = Room::default();
        assert!(room.begin(id(1)) && room.begin(id(2)));
        room.resolve(id(1), Accepted(id(11))).unwrap();
        assert!(room.resolve(id(1), Accepted(id(12))).is_err());
        assert!(room.resolve(id(2), Accepted(id(11))).is_err());
        assert_eq!(room.remote_count(), 1);
        assert_eq!(room.state(id(2)), Some(State::Attempted));
    }
}
