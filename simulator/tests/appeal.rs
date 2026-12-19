//! End-to-end selected appeal mechanics through public World APIs. Admission/evidence and collective
//! authorization are supplied fixtures; no test purports to settle the open appeal financial contract.
use facety_sim::amount::Amount;
use facety_sim::chekharda::{CouncilOutcome, Side};
use facety_sim::world::{AppealExecution, AppealInitiator, AppealStage, AppealVote, Config, DisputeId, TransactionTarget, World, COEF_ONE, DAY};

fn world() -> World {
    let mut pairs = Vec::new();
    for id in 0..12 {
        for offset in [1, 2] {
            let other = (id + offset) % 12;
            let pair = (id.min(other), id.max(other));
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
        }
    }
    World::new(Config { base_stake: Some(7), ..Config::default() }, 12, &pairs)
}

fn active_case() -> (World, u32) {
    let mut w = world();
    for id in (0..12).filter(|&id| id != 5) {
        w.create_self_id(id).unwrap();
    }
    w.create_self_id(5).unwrap();
    w.tick(DAY);
    for _ in 0..6 {
        for id in 0..5 {
            w.create_self_id(id).unwrap();
        }
        w.tick(w.now() + DAY);
    }
    for id in [0, 1] {
        for right in w.eligible_emissions(id, DAY) {
            w.convert_to_collector(id, right).unwrap();
        }
    }
    assert!(w.xp(0) > w.xp(5));
    let prior = w.record_case_opening(&[0, 5]).unwrap();
    w.tick(w.now() + DAY);
    (w, prior)
}

fn closed_wrongful_case() -> (World, u32) {
    let (mut w, prior) = active_case();
    w.tick(w.case_deadline(prior).unwrap());
    assert_eq!(w.settle_case(prior, None).unwrap().winner, Side::Accuser);
    assert!(!w.accepted(5));
    w.audit().unwrap();
    (w, prior)
}

fn opening(w: &mut World, prior: u32, initiator: AppealInitiator) -> u32 {
    let request = w.request_appeal(prior, 5).unwrap();
    let appeal = w.record_transaction_appeal_fixture(request, TransactionTarget::Opening(prior), initiator).unwrap();
    w.audit().unwrap();
    appeal
}

fn vote_and_close(w: &mut World, appeal: u32, choice: AppealVote) {
    let round = w.appeal(appeal).unwrap().active_round().unwrap().clone();
    let member = round.members[0];
    assert!(w.appeal_ballot(appeal, member, round.number, choice));
    w.tick(w.appeal(appeal).unwrap().deadline().unwrap());
    w.audit().unwrap();
}

#[test]
fn wrongful_sanction_request_pending_vote_and_precise_restoration_end_to_end() {
    let (mut w, prior) = closed_wrongful_case();
    let debt = w.debt(5);
    let minted = w.minted();
    let supply = w.supply();
    let burned = w.burned();
    let units = w.responsibility_units(5);
    let prior_history = w.case_outcome(prior).unwrap().clone();
    let other = w.begin_case(&[1, 2]).unwrap();
    let appeal = opening(&mut w, prior, AppealInitiator::Participant(2));
    let recorded = w.now();
    assert_eq!(w.appeal(appeal).unwrap().stage, AppealStage::Pending);
    assert!(!w.held(0));
    assert!(w.held(2), "the unrelated case predates the appeal");
    assert!(w.appeal(appeal).unwrap().deadline().is_none());
    assert!(w.resolve_appeal(appeal).is_err());
    assert!(!w.appeal_ballot(appeal, 0, 0, AppealVote::ReverseAndRestore));
    w.tick(recorded + DAY - 1);
    assert!(!w.held(0));
    w.tick(recorded + DAY);
    assert!(w.held(0) && w.held(2));
    assert_eq!(w.appeal(appeal).unwrap().deadline(), Some(recorded + 8 * DAY));
    assert_eq!(w.appeal(appeal).unwrap().active_round().unwrap().members, w.council());
    let financial_state = (w.stats.staked, w.stats.debt_created, w.burned(), w.debt(5));
    vote_and_close(&mut w, appeal, AppealVote::Defer);
    assert_eq!((w.stats.staked, w.stats.debt_created, w.burned(), w.debt(5)), financial_state);
    assert!(!w.accepted(5));
    assert!(w.resolve_appeal(appeal).is_err());
    vote_and_close(&mut w, appeal, AppealVote::ReverseAndRestore);
    assert!(!w.accepted(5), "recognition records authority; execution is a distinct operation");
    let executed = w.resolve_appeal(appeal).unwrap();
    let AppealExecution::Restored(outcome) = &executed else { panic!("restoration failed: {executed:?}") };
    assert!(outcome.status_restored);
    assert_eq!(outcome.responsibility_units, 5, "original author plus four creation-time guarantors");
    assert_eq!(outcome.debt_cancelled, w.stats.debt_cancelled);
    assert!(!debt.is_zero());
    assert!(w.debt(5).is_zero());
    assert_eq!(w.responsibility_units(5), units + 1);
    assert_eq!(w.coefficient(5), COEF_ONE);
    assert!(w.accepted(5));
    assert_eq!(w.case_outcome(prior).unwrap(), &prior_history, "reversal preserves the original decision and accounting history");
    assert!(w.held(2) && w.held(1), "the unrelated case owns its own holds");
    assert!(!w.held(0) && !w.held(5));
    assert_eq!((w.minted(), w.supply(), w.burned()), (minted, supply, burned), "no restored assets or catch-up issuance");
    assert!(w.create_self_id(2).is_err(), "other holds still bar activity");
    let stats = (w.stats.restorations, w.stats.units_restored, w.stats.debt_cancelled);
    assert_eq!(w.resolve_appeal(appeal).unwrap(), executed);
    assert_eq!((w.stats.restorations, w.stats.units_restored, w.stats.debt_cancelled), stats);
    assert!(w.cancel_case_opening(prior, 0).is_err());
    w.settle_case(other, Some(Side::Accused)).unwrap();
    w.tick(w.now());
    let new_act = w.create_self_id(5).unwrap();
    assert!(!w.act_guarantors(new_act).is_empty());
    w.audit().unwrap();
}

#[test]
fn either_appeal_order_cancels_only_its_unpaid_fifo_remainder() {
    // Three funded openings. Each accused can pay the award in full; their sole common guarantor
    // has spent its only right, so the three separate 7 FCTY liabilities all become debt.
    let mut base = World::new(Config { base_stake: Some(7), ..Config::default() }, 7, &[(0, 1), (0, 2), (0, 3), (3, 4), (3, 5), (3, 6)]);
    let guarantor = 3;
    let right = base.create_self_id(guarantor).unwrap();
    base.tick(DAY);
    base.open_valence(guarantor, 1, right).unwrap();
    for day in 0..21 {
        let funding = base.create_self_id(0).unwrap();
        if day < 7 {
            for id in [1, 4, 5, 6] {
                base.create_self_id(id).unwrap();
            }
        }
        base.tick(base.now() + DAY);
        base.convert_to_collector(0, funding).unwrap();
    }
    let cases = [4, 5, 6].map(|id| base.record_case_opening(&[0, id]).unwrap());
    base.tick(base.now() + DAY);
    base.tick(base.case_deadline(cases[0]).unwrap());
    let histories = cases.map(|case| base.settle_case(case, None).unwrap());
    assert_eq!(base.liquid(0), Amount::coins(42), "three transfers plus the released stakes");
    assert_eq!((base.debt(guarantor), base.stats.debt_created), (Amount::coins(21), Amount::coins(21)));
    base.audit().unwrap();

    // Explicit expectations span partial payment, the FIFO boundary and payment into later claims.
    for (paid, remaining) in [(5, [2, 7, 7]), (7, [0, 7, 7]), (9, [0, 5, 7]), (16, [0, 0, 5])] {
        let mut repaid = base.clone();
        for _ in 0..paid {
            repaid.create_self_id(guarantor).unwrap();
            repaid.tick(repaid.now() + DAY);
        }
        let burned = base.burned() + Amount::coins(paid);
        assert_eq!(repaid.burned(), burned);
        for order in [[0, 1], [1, 0]] {
            let mut w = repaid.clone();
            let mut outstanding = Amount::coins(21 - paid);
            let mut cancelled = Amount::ZERO;
            for i in order {
                let request = w.request_appeal(cases[i], guarantor).unwrap();
                let appeal = w.record_appeal_opening_fixture(request, AppealInitiator::TrustedCollectiveCouncil).unwrap();
                w.tick(w.now() + DAY);
                vote_and_close(&mut w, appeal, AppealVote::ReverseAndRestore);
                assert_eq!(w.debt(guarantor), outstanding, "recognition is not execution");
                let executed = w.resolve_appeal(appeal).unwrap();
                let AppealExecution::Restored(result) = &executed else { panic!("expected a reversal, got {executed:?}") };
                let due = Amount::coins(remaining[i]);
                assert_eq!(result.debt_cancelled, due);
                outstanding -= due;
                cancelled += due;
                assert_eq!(w.resolve_appeal(appeal).unwrap(), executed);
                assert_eq!((w.debt(guarantor), w.stats.debt_cancelled), (outstanding, cancelled));
                assert_eq!((w.debt_repaid(guarantor), w.burned()), (Amount::coins(paid), burned));
                assert_eq!((w.supply(), w.liquid(0)), (repaid.supply(), base.liquid(0)));
                for (case, history) in cases.iter().zip(&histories) {
                    assert_eq!(w.case_outcome(*case), Some(history));
                }
                w.audit().unwrap();
            }
            assert_eq!(w.debt(guarantor), Amount::coins(remaining[2]));
            assert!(w.accepted(4) && w.accepted(5) && !w.accepted(6));
        }
    }
}

#[test]
fn reversing_a_defense_win_preserves_the_forfeit_and_cancels_only_fractional_arrears() {
    let (mut w, prior) = active_case();
    let defender_balance = w.liquid(1);
    w.join_case(prior, 1).unwrap();
    w.join_case(prior, 2).unwrap();
    w.tick(w.case_deadline(prior).unwrap());
    let history = w.settle_case(prior, Some(Side::Accused)).unwrap();
    assert_eq!(history.losers, [0, 2]);
    let award = defender_balance + Amount::coins(7);
    assert_eq!((w.liquid(0), w.liquid(1)), (Amount::ZERO, award));
    // Position 3 owes 7 * 1.2^2 = 10.08. Ten later maturities burn 10, leaving exactly 0.08.
    let remainder = Amount::from_atoms(80_000_000_000);
    assert_eq!(w.debt(2), Amount::coins(10) + remainder);
    let burned = w.burned();
    for _ in 0..10 {
        w.create_self_id(2).unwrap();
        w.tick(w.now() + DAY);
    }
    let request = w.request_appeal(prior, 2).unwrap();
    let appeal = w.record_appeal_opening_fixture(request, AppealInitiator::TrustedCollectiveCouncil).unwrap();
    w.tick(w.now() + DAY);
    vote_and_close(&mut w, appeal, AppealVote::ReverseAndRestore);
    assert_eq!(w.debt(2), remainder);
    let AppealExecution::Restored(result) = w.resolve_appeal(appeal).unwrap() else { panic!("expected reversal") };
    assert_eq!((result.debt_cancelled, result.penalty_events), (remainder, 2));
    assert_eq!((w.debt(2), w.debt_repaid(2), w.burned()), (Amount::ZERO, Amount::coins(10), burned + Amount::coins(10)));
    assert_eq!((w.liquid(0), w.liquid(1)), (Amount::ZERO, award));
    assert_eq!((w.coefficient(0), w.coefficient(2)), (COEF_ONE, COEF_ONE));
    assert_eq!(w.case_outcome(prior), Some(&history));
    assert!(w.accepted(5), "restoration alone cannot impose a new identity sanction");
    w.audit().unwrap();
}

#[test]
fn appeal_admission_checks_canonical_transaction_and_qualification_atomically() {
    let (mut w, prior) = closed_wrongful_case();
    assert!(w.request_appeal(u32::MAX, 5).is_err());
    assert!(w.request_appeal(prior, u32::MAX).is_err());
    assert!(w.request_appeal(prior, 11).is_err());
    let request = w.request_appeal(prior, 5).unwrap();
    for initiator in [0, 5, 11, u32::MAX] {
        assert!(w.record_appeal_opening_fixture(request, AppealInitiator::Participant(initiator)).is_err());
        assert!(w.appeal(0).is_none());
    }
    assert_eq!(w.record_appeal_opening_fixture(request, AppealInitiator::TrustedCollectiveCouncil).unwrap(), 0);
    let fixture = w.begin_case(&[1, 10]).unwrap();
    w.tick(w.case_deadline(fixture).unwrap());
    w.settle_case(fixture, None).unwrap();
    let fixture_request = w.request_appeal(fixture, 10).unwrap();
    assert!(w.record_appeal_opening_fixture(fixture_request, AppealInitiator::TrustedCollectiveCouncil).unwrap_err().0.contains("no recorded opening"));
    w.audit().unwrap();
}

#[test]
fn typed_appeal_targets_reject_aliases_and_unrelated_openings_before_mutation() {
    let (mut w, prior) = closed_wrongful_case();
    w.create_self_id(0).unwrap();
    w.tick(w.now() + DAY);
    let inv = w.create_invitation(0, w.eligible_emission(0).unwrap()).unwrap();
    let unrelated = w.record_case_opening(&[0, 10]).unwrap();
    let request = w.request_appeal(prior, 5).unwrap();
    assert_eq!(inv, prior, "a real invitation deliberately aliases the prior opening ID");
    assert!(w.transaction_provenance(TransactionTarget::SelfId(prior)).is_ok());
    assert!(w.transaction_provenance(TransactionTarget::Invitation(prior)).is_ok());
    assert!(w.transaction_provenance(TransactionTarget::Opening(unrelated)).is_ok());
    let before = w.clone();
    for target in [
        TransactionTarget::SelfId(prior),
        TransactionTarget::Invitation(prior),
        TransactionTarget::SelfIdOpening(prior),
        TransactionTarget::Opening(unrelated),
        TransactionTarget::Opening(u32::MAX),
    ] {
        let error = w.record_transaction_appeal_fixture(request, target, AppealInitiator::TrustedCollectiveCouncil).unwrap_err();
        assert!(error.0.contains("requested prior opening transaction"));
        assert!(w.appeal(0).is_none());
        assert_eq!(w.appeal_request(request), before.appeal_request(request));
        assert!(w.appeal_request(request + 1).is_none());
        assert_eq!(w.case_opening(unrelated), before.case_opening(unrelated));
        assert_eq!(w.case_outcome(prior), before.case_outcome(prior));
        assert_eq!(format!("{:?}", w.stats), format!("{:?}", before.stats));
        assert_eq!(
            (w.now(), w.minted(), w.burned(), w.vault(), w.pending_openings()),
            (before.now(), before.minted(), before.burned(), before.vault(), before.pending_openings())
        );
        for id in 0..w.len() as u32 {
            assert_eq!((w.xp(id), w.coefficient(id), w.responsibility_units(id)), (before.xp(id), before.coefficient(id), before.responsibility_units(id)));
            assert_eq!((w.liquid(id), w.spendable(id), w.debt(id)), (before.liquid(id), before.spendable(id), before.debt(id)));
            assert_eq!((w.accepted(id), w.held(id), w.path_blocked(id)), (before.accepted(id), before.held(id), before.path_blocked(id)));
        }
        w.audit().unwrap();
    }
    let typed = w.record_transaction_appeal_fixture(request, TransactionTarget::Opening(prior), AppealInitiator::TrustedCollectiveCouncil).unwrap();
    let mut implicit = before;
    let legacy = implicit.record_appeal_opening_fixture(request, AppealInitiator::TrustedCollectiveCouncil).unwrap();
    assert_eq!((typed, legacy), (0, 0), "refused targets allocate no appeal ID");
    assert_eq!(w.appeal(typed), implicit.appeal(legacy), "the compatibility entrypoint uses the same typed transition");
    assert_eq!(w.appeal(typed).unwrap().target(), TransactionTarget::Opening(prior));
    w.audit().unwrap();
}

#[test]
fn pending_guarantor_cancellation_is_free_and_active_withdrawal_refuses() {
    let (mut w, prior) = closed_wrongful_case();
    let cancelled = opening(&mut w, prior, AppealInitiator::Participant(2));
    let state = (w.supply(), w.stats.staked, w.stats.debt_created);
    let guarantor = w.appeal(cancelled).unwrap().guarantors[0];
    assert!(w.cancel_appeal_opening(cancelled, 11).is_err());
    w.cancel_appeal_opening(cancelled, guarantor).unwrap();
    assert_eq!(w.appeal(cancelled).unwrap().cancelled_by, Some(guarantor));
    assert!(w.cancel_appeal_opening(cancelled, 2).is_err());
    w.tick(w.now() + DAY);
    assert_eq!(w.appeal(cancelled).unwrap().stage, AppealStage::Cancelled);
    assert_eq!((w.supply(), w.stats.staked, w.stats.debt_created), state);
    assert!(!w.held(0) && !w.held(2));
    let active = opening(&mut w, prior, AppealInitiator::Participant(2));
    w.tick(w.now() + DAY);
    let record = w.appeal(active).unwrap().clone();
    assert!(w.cancel_appeal_opening(active, 2).is_err());
    assert_eq!(w.appeal(active).unwrap(), &record);
    vote_and_close(&mut w, active, AppealVote::ConfirmPriorVerdict);
    assert!(w.cancel_appeal_opening(active, 2).is_err());
    let state = (w.xp(5), w.debt(5), w.supply(), w.stats.restorations);
    assert_eq!(w.resolve_appeal(active), Ok(AppealExecution::Confirmed));
    assert_eq!((w.xp(5), w.debt(5), w.supply(), w.stats.restorations), state);
    assert!(!w.accepted(5));
    w.audit().unwrap();
}

#[test]
fn round_snapshots_cutoffs_and_ballot_replays_preserve_all_timely_choices() {
    let (mut w, prior) = closed_wrongful_case();
    let appeal = opening(&mut w, prior, AppealInitiator::TrustedCollectiveCouncil);
    w.tick(w.now() + DAY);
    let members = w.appeal(appeal).unwrap().active_round().unwrap().members.clone();
    assert_eq!(members.len(), 3);
    let deadline = w.appeal(appeal).unwrap().deadline().unwrap();
    assert!(!w.appeal_ballot(appeal, 11, 0, AppealVote::ReverseAndRestore));
    assert!(w.appeal_ballot(appeal, members[0], 0, AppealVote::ReverseAndRestore));
    assert!(!w.appeal_ballot(appeal, members[0], 0, AppealVote::ConfirmPriorVerdict));
    w.tick(deadline - 1);
    assert_eq!(w.appeal(appeal).unwrap().stage, AppealStage::Active);
    assert!(w.appeal_ballot(appeal, members[1], 0, AppealVote::ConfirmPriorVerdict));
    assert!(w.appeal_ballot(appeal, members[2], 0, AppealVote::Defer));
    w.tick(deadline);
    let record = w.appeal(appeal).unwrap().clone();
    assert_eq!(record.rounds[0].outcome, CouncilOutcome::AutomaticDefer);
    assert_eq!(record.deadline(), Some(deadline + 7 * DAY));
    assert_eq!(record.active_round().unwrap().members, w.council());
    assert!(record.active_ballots.is_empty());
    assert!(!w.appeal_ballot(appeal, members[0], 0, AppealVote::ReverseAndRestore));
    w.tick(deadline);
    assert_eq!(w.appeal(appeal).unwrap(), &record, "replaying a cutoff adds no interval");
    vote_and_close(&mut w, appeal, AppealVote::ConfirmPriorVerdict);
    let deadline = w.appeal(appeal).unwrap().deadline().unwrap();
    assert_eq!(w.now(), deadline);
    assert!(!w.appeal_ballot(appeal, members[0], 1, AppealVote::ReverseAndRestore));
    w.resolve_appeal(appeal).unwrap();
    w.audit().unwrap();
}

#[test]
fn appeal_occupies_the_prior_openers_slot_and_releases_maturity_only_after_execution() {
    let (mut w, prior) = closed_wrongful_case();
    let act = w.create_self_id(0).unwrap();
    let request = w.request_appeal(prior, 5).unwrap();
    let initiator = AppealInitiator::TrustedCollectiveCouncil;
    for right in w.eligible_emissions(2, DAY) {
        w.convert_to_collector(2, right).unwrap();
    }
    let spendable = w.spendable(2);
    let ordinary = w.record_case_opening(&[2, 0]).unwrap();
    assert_eq!(w.spendable(2), spendable - Amount::coins(7), "the ordinary opening is funded at filing");
    assert!(w.record_appeal_opening_fixture(request, initiator).is_err(), "both target the prior opener");
    w.cancel_case_opening(ordinary, 2).unwrap();
    assert_eq!(w.spendable(2), spendable);
    // The trusted core appeal fixture has no selected financial contract: its slot is reserved without collateral.
    let appeal = w.record_appeal_opening_fixture(request, initiator).unwrap();
    assert_eq!(w.spendable(2), spendable);
    let refuse_duplicates = |w: &mut World| {
        let before = w.appeal(appeal).unwrap().clone();
        assert!(w.record_case_opening(&[2, 0]).is_err());
        assert!(w.record_appeal_opening_fixture(request, initiator).is_err());
        assert!(w.appeal(appeal + 1).is_none());
        assert_eq!(w.appeal(appeal), Some(&before));
    };
    refuse_duplicates(&mut w);
    w.tick(w.now() + DAY);
    refuse_duplicates(&mut w);
    assert_eq!(w.maturity_hold(act), Some(DisputeId::Appeal(appeal)));
    vote_and_close(&mut w, appeal, AppealVote::Defer);
    refuse_duplicates(&mut w);
    vote_and_close(&mut w, appeal, AppealVote::ReverseAndRestore);
    refuse_duplicates(&mut w);
    assert!(w.transaction_provenance(TransactionTarget::SelfId(act)).unwrap().xp_receipt.is_none());
    assert!(matches!(w.resolve_appeal(appeal), Ok(AppealExecution::Restored(_))));
    assert_eq!(w.transaction_provenance(TransactionTarget::SelfId(act)).unwrap().xp_receipt.unwrap().credited_at, w.now());
    let state = (w.responsibility_units(5), w.coefficient(5), w.stats.restorations, w.supply(), w.stats.maturities_released);
    assert!(matches!(w.resolve_appeal(appeal), Ok(AppealExecution::Restored(_))));
    assert_eq!((w.responsibility_units(5), w.coefficient(5), w.stats.restorations, w.supply(), w.stats.maturities_released), state);
    assert!(w.accepted(5));
    // Slot is free; replay of the already reversed prior case is still a separate historical restriction.
    assert!(w.record_appeal_opening_fixture(request, initiator).unwrap_err().0.contains("unreversed"));
    w.audit().unwrap();
}

#[test]
fn batched_time_equals_incremental_rounds_and_recording_has_no_new_revalidation_gate() {
    let (mut w, prior) = closed_wrongful_case();
    let appeal = opening(&mut w, prior, AppealInitiator::Participant(2));
    let request_council = w.council().to_vec();
    w.penalize_xp(2, 1.0);
    w.invalidate_identity(2);
    let start = w.now();
    let mut stepped = w.clone();
    w.tick(start + 24 * DAY);
    for hour in start + 1..=start + 24 * DAY {
        stepped.tick(hour);
    }
    assert_eq!(w.appeal(appeal), stepped.appeal(appeal));
    let record = w.appeal(appeal).unwrap();
    assert_eq!(record.activated_at, Some(start + DAY));
    assert_eq!(record.rounds.len(), 3);
    assert_ne!(record.electorates[0].members, request_council, "electorate taken at activation after the membership change");
    assert!(!record.electorates[0].members.contains(&2));
    assert!(w.held(2), "accepted recording activates without a new eligibility veto");
    w.audit().unwrap();
    stepped.audit().unwrap();
}

#[test]
fn fee_free_link_repair_preserves_unrelated_debt_restrictions_at_both_endpoints() {
    let (w, _) = closed_wrongful_case();
    assert!(w.debt(6) > Amount::ZERO);
    for (a, b) in [(6, 1), (1, 6)] {
        let mut trial = w.clone();
        let before = (trial.used_slots_of(a), trial.used_slots_of(b), trial.burned(), trial.graph().edge_count());
        assert!(trial.restore_link(a, b).is_err());
        assert_eq!((trial.used_slots_of(a), trial.used_slots_of(b), trial.burned(), trial.graph().edge_count()), before);
        trial.audit().unwrap();
    }
}
