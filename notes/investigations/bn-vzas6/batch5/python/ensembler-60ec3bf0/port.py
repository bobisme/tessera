"""Port of the membership part of ensembler's Ensemble, for join_as_spectator."""

import unittest
from dataclasses import dataclass
from datetime import UTC, datetime
from enum import Enum, auto

MAX_ACCEPTED_MEMBERS = 5


class EnsembleCanceled(Exception):
    pass


class EnsembleCompleted(Exception):
    pass


class EnsembleFullException(Exception):
    pass


@dataclass(frozen=True)
class MemberId:
    id: int


@dataclass(frozen=True)
class EnsembleId:
    id: int

    def __str__(self) -> str:
        return f"EnsembleId={self.id}"


class EnsembleState(Enum):
    SCHEDULED = auto()
    COMPLETED = auto()
    CANCELED = auto()


class Ensemble:
    def __init__(self, name: str, start_date_time: datetime) -> None:
        self.id: EnsembleId | None = None
        self.name = name
        self.start_date_time = start_date_time
        self.spectators: set[MemberId] = set()
        self._accepted: set[MemberId] = set()
        self._declined: set[MemberId] = set()
        self._state = EnsembleState.SCHEDULED

    @property
    def accepted_members(self) -> frozenset[MemberId]:
        return frozenset(self._accepted)

    @property
    def accepted_count(self) -> int:
        return len(self._accepted)

    @property
    def declined_members(self) -> frozenset[MemberId]:
        return frozenset(self._declined)

    def is_accepted(self, member_id: MemberId) -> bool:
        return member_id in self._accepted

    def accepted_by(self, member_id: MemberId) -> None:
        self._require_not_completed()
        self._require_not_canceled()
        if self.accepted_count == MAX_ACCEPTED_MEMBERS:
            raise EnsembleFullException(f"Currently have {self.accepted_count} registered.")
        self._accepted.add(member_id)
        self._declined.discard(member_id)

    def declined_by(self, member_id: MemberId) -> None:
        self._accepted.discard(member_id)
        self._declined.add(member_id)

    def join_as_spectator(self, member_id: MemberId) -> None:
        self.spectators.add(member_id)
        self._accepted.discard(member_id)
        self._declined.discard(member_id)

    def complete(self) -> None:
        self._require_not_canceled()
        self._state = EnsembleState.COMPLETED

    def cancel(self) -> None:
        self._require_not_completed()
        self._state = EnsembleState.CANCELED

    def _require_not_completed(self) -> None:
        if self._state is EnsembleState.COMPLETED:
            raise EnsembleCompleted(f"Ensemble ({self.id}) is Completed")

    def _require_not_canceled(self) -> None:
        if self._state is EnsembleState.CANCELED:
            raise EnsembleCanceled(f"Ensemble ({self.id}) is Canceled")


def _accept_count_members_for(count: int, ensemble: Ensemble) -> None:
    for i in range(count):
        ensemble.accepted_by(MemberId(i))


class EnsembleMembersTest(unittest.TestCase):
    def setUp(self) -> None:
        self.ensemble = Ensemble("ensemble", datetime.now(UTC))

    def test_new_ensemble_has_zero_participants(self) -> None:
        self.assertEqual(self.ensemble.accepted_count, 0)
        self.assertEqual(self.ensemble.accepted_members, set())
        self.assertEqual(self.ensemble.spectators, set())

    def test_join_as_spectator_ensemble_remembers_the_member(self) -> None:
        self.ensemble.join_as_spectator(MemberId(123))
        self.assertEqual(self.ensemble.spectators, {MemberId(123)})

    def test_accepted_member_when_join_as_spectator_removes_from_accepted(self) -> None:
        self.ensemble.accepted_by(MemberId(123))
        self.ensemble.join_as_spectator(MemberId(123))
        self.assertEqual(self.ensemble.accepted_members, set())
        self.assertEqual(self.ensemble.spectators, {MemberId(123)})

    def test_declined_member_when_join_as_spectator_removes_from_declined(self) -> None:
        self.ensemble.declined_by(MemberId(123))
        self.ensemble.join_as_spectator(MemberId(123))
        self.assertEqual(self.ensemble.declined_members, set())
        self.assertEqual(self.ensemble.spectators, {MemberId(123)})

    def test_accept_member_by_id_with_ensemble_remembers_the_member(self) -> None:
        self.ensemble.accepted_by(MemberId(123))
        self.assertEqual(self.ensemble.accepted_count, 1)
        self.assertEqual(self.ensemble.accepted_members, {MemberId(123)})

    def test_accepted_member_is_found_as_registered_by_member_id(self) -> None:
        self.ensemble.accepted_by(MemberId(97))
        self.assertTrue(self.ensemble.is_accepted(MemberId(97)))

    def test_non_existent_member_is_not_found_as_registered_by_member_id(self) -> None:
        self.assertFalse(self.ensemble.is_accepted(MemberId(73)))

    def test_accepting_multiple_members_results_in_that_many_registered_members(self) -> None:
        for count in (2, 3, 4, 5):
            with self.subTest(count=count):
                self.setUp()
                _accept_count_members_for(count, self.ensemble)
                self.assertEqual(self.ensemble.accepted_count, count)

    def test_attempting_to_register_more_than_five_members_throws_exception(self) -> None:
        for count in (6, 7):
            with self.subTest(count=count):
                self.setUp()
                with self.assertRaises(EnsembleFullException):
                    _accept_count_members_for(count, self.ensemble)


if __name__ == "__main__":
    unittest.main()
