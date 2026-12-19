//! An order's console note (`OrderRec::note`): what the order waits for, or
//! the last thing that went wrong. Stored and shown as one string, e.g.
//! `release_pending` or `outcome_pending:ruled`; read here into a `Note`, so
//! the flow and the console decide on the variant, never on the text.
//!
//! Every string reads back to itself: `Note::from(s).to_string() == s`, so
//! notes written by earlier builds load unchanged.

use std::fmt;

use serde::{Deserialize, Serialize};

/// An order's console note. Never holds a secret.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Note {
    /// No note (the empty string).
    #[default]
    None,
    /// `release_pending[:<error>]`: the release is due but sending is off,
    /// or the send failed with the error code given.
    ReleasePending(Option<String>),
    /// `t1_refund_pending[:<error>]`: the T1 refund is due but sending is
    /// off, or the send failed with the error code given.
    T1Pending(Option<String>),
    /// `judge_not_accepted[:<error>]`: the judge never accepted the case
    /// (`acceptOverdue`); the credential is revoked and the full refund
    /// (`seller-refund`) is due, but sending is off, or the send failed with
    /// the error code given.
    JudgeNotAccepted(Option<String>),
    /// `ruling_after_refund_request`: the buyer asked for a refund
    /// (credential revoked), then a ruling or settlement paid the seller a
    /// share. Not applied by itself.
    RulingAfterRefund,
    /// `completed_after_refund_request`: the buyer asked for a refund
    /// (credential revoked), but had confirmed in Eravon just before: the
    /// seller was paid in full.
    CompletedAfterRefund,
    /// `outcome_pending:<state>`: the case is ruled or settled, but its
    /// `Closed` event is not there yet.
    OutcomePending(String),
    /// `outcome_unread`: the case is closed but the outcome could not be read
    /// from the chain. Tried again each pass.
    OutcomeUnread,
    /// `not_opened:<state>`: cleared, but Eravon has not opened the order.
    NotOpened(String),
    /// `operator_check:<state>`: a chain state the flow leaves to the operator.
    OperatorCheck(String),
    /// `refund_waits_dispute:<state>`: the refund waits for the dispute.
    RefundWaitsDispute(String),
    /// `sending_off`: a send is due but the operator has not turned sending on.
    SendingOff,
    /// `found_without_receipt`: an order found in Eravon with no receipt here.
    FoundWithoutReceipt,
    /// `no_credential`: the order has no credential to deliver.
    NoCredential,
    /// `claim_not_sent`: the delivery claim was not sent.
    ClaimNotSent,
    /// `refund_not_sent`: the refund was not sent.
    RefundNotSent,
    /// `confirm_sent`: the buyer's signed confirmation (Keep and unlock)
    /// was relayed; the cap lifts once the chain shows it.
    ConfirmSent,
    /// `refund_sent`: the refund was sent; the order ends once the chain
    /// shows it and the money left the order contract.
    RefundSent,
    /// `refund_stuck`: a refund sent earlier is not on chain yet; it is sent
    /// again.
    RefundStuck,
    /// `refund_owed`: the case refunded the buyer, but the push to the
    /// buyer's refund address failed; the money waits in the order contract
    /// until it is swept.
    RefundOwed,
    /// `refund_unread`: the case refunded the buyer, but whether the money
    /// left the order contract could not be read. Tried again.
    RefundUnread,
    /// Any other text: a flow error code, or the state an order ended in.
    Other(String),
}

const RELEASE_PENDING: &str = "release_pending";
const T1_PENDING: &str = "t1_refund_pending";
const JUDGE_NOT_ACCEPTED: &str = "judge_not_accepted";
const RULING_AFTER_REFUND: &str = "ruling_after_refund_request";
const COMPLETED_AFTER_REFUND: &str = "completed_after_refund_request";
const OUTCOME_PENDING: &str = "outcome_pending";
const OUTCOME_UNREAD: &str = "outcome_unread";
const NOT_OPENED: &str = "not_opened";
const OPERATOR_CHECK: &str = "operator_check";
const REFUND_WAITS_DISPUTE: &str = "refund_waits_dispute";
const SENDING_OFF: &str = "sending_off";
const FOUND_WITHOUT_RECEIPT: &str = "found_without_receipt";
const NO_CREDENTIAL: &str = "no_credential";
const CLAIM_NOT_SENT: &str = "claim_not_sent";
const REFUND_NOT_SENT: &str = "refund_not_sent";
const CONFIRM_SENT: &str = "confirm_sent";
const REFUND_SENT: &str = "refund_sent";
const REFUND_STUCK: &str = "refund_stuck";
const REFUND_OWED: &str = "refund_owed";
const REFUND_UNREAD: &str = "refund_unread";

impl Note {
    /// The order waits for the operator: it shows in the console's queue.
    pub fn needs_operator(&self) -> bool {
        matches!(
            self,
            Note::ReleasePending(_)
                | Note::T1Pending(_)
                | Note::JudgeNotAccepted(_)
                | Note::RulingAfterRefund
                | Note::CompletedAfterRefund
                | Note::RefundStuck
                | Note::RefundOwed
                | Note::RefundUnread
        )
    }
}

impl From<&str> for Note {
    fn from(s: &str) -> Note {
        let tagged = |tag: &str| {
            s.strip_prefix(tag)
                .and_then(|r| r.strip_prefix(':'))
                .map(str::to_string)
        };
        match s {
            "" => return Note::None,
            RELEASE_PENDING => return Note::ReleasePending(None),
            T1_PENDING => return Note::T1Pending(None),
            JUDGE_NOT_ACCEPTED => return Note::JudgeNotAccepted(None),
            RULING_AFTER_REFUND => return Note::RulingAfterRefund,
            COMPLETED_AFTER_REFUND => return Note::CompletedAfterRefund,
            OUTCOME_UNREAD => return Note::OutcomeUnread,
            SENDING_OFF => return Note::SendingOff,
            FOUND_WITHOUT_RECEIPT => return Note::FoundWithoutReceipt,
            NO_CREDENTIAL => return Note::NoCredential,
            CLAIM_NOT_SENT => return Note::ClaimNotSent,
            REFUND_NOT_SENT => return Note::RefundNotSent,
            CONFIRM_SENT => return Note::ConfirmSent,
            REFUND_SENT => return Note::RefundSent,
            REFUND_STUCK => return Note::RefundStuck,
            REFUND_OWED => return Note::RefundOwed,
            REFUND_UNREAD => return Note::RefundUnread,
            _ => {}
        }
        if let Some(e) = tagged(RELEASE_PENDING) {
            Note::ReleasePending(Some(e))
        } else if let Some(e) = tagged(T1_PENDING) {
            Note::T1Pending(Some(e))
        } else if let Some(e) = tagged(JUDGE_NOT_ACCEPTED) {
            Note::JudgeNotAccepted(Some(e))
        } else if let Some(st) = tagged(OUTCOME_PENDING) {
            Note::OutcomePending(st)
        } else if let Some(st) = tagged(NOT_OPENED) {
            Note::NotOpened(st)
        } else if let Some(st) = tagged(OPERATOR_CHECK) {
            Note::OperatorCheck(st)
        } else if let Some(st) = tagged(REFUND_WAITS_DISPUTE) {
            Note::RefundWaitsDispute(st)
        } else {
            Note::Other(s.to_string())
        }
    }
}

impl From<String> for Note {
    fn from(s: String) -> Note {
        Note::from(s.as_str())
    }
}

impl From<Note> for String {
    fn from(n: Note) -> String {
        n.to_string()
    }
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tagged = |f: &mut fmt::Formatter<'_>, tag: &str, rest: &Option<String>| match rest {
            Some(r) => write!(f, "{tag}:{r}"),
            None => f.write_str(tag),
        };
        match self {
            Note::None => Ok(()),
            Note::ReleasePending(e) => tagged(f, RELEASE_PENDING, e),
            Note::T1Pending(e) => tagged(f, T1_PENDING, e),
            Note::JudgeNotAccepted(e) => tagged(f, JUDGE_NOT_ACCEPTED, e),
            Note::RulingAfterRefund => f.write_str(RULING_AFTER_REFUND),
            Note::CompletedAfterRefund => f.write_str(COMPLETED_AFTER_REFUND),
            Note::OutcomePending(st) => write!(f, "{OUTCOME_PENDING}:{st}"),
            Note::OutcomeUnread => f.write_str(OUTCOME_UNREAD),
            Note::NotOpened(st) => write!(f, "{NOT_OPENED}:{st}"),
            Note::OperatorCheck(st) => write!(f, "{OPERATOR_CHECK}:{st}"),
            Note::RefundWaitsDispute(st) => write!(f, "{REFUND_WAITS_DISPUTE}:{st}"),
            Note::SendingOff => f.write_str(SENDING_OFF),
            Note::FoundWithoutReceipt => f.write_str(FOUND_WITHOUT_RECEIPT),
            Note::NoCredential => f.write_str(NO_CREDENTIAL),
            Note::ClaimNotSent => f.write_str(CLAIM_NOT_SENT),
            Note::RefundNotSent => f.write_str(REFUND_NOT_SENT),
            Note::ConfirmSent => f.write_str(CONFIRM_SENT),
            Note::RefundSent => f.write_str(REFUND_SENT),
            Note::RefundStuck => f.write_str(REFUND_STUCK),
            Note::RefundOwed => f.write_str(REFUND_OWED),
            Note::RefundUnread => f.write_str(REFUND_UNREAD),
            Note::Other(s) => f.write_str(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Notes as earlier builds wrote them, with what they read as.
    fn written() -> Vec<(&'static str, Note)> {
        vec![
            ("", Note::None),
            ("release_pending", Note::ReleasePending(None)),
            (
                "release_pending:eravon_timeout",
                Note::ReleasePending(Some("eravon_timeout".into())),
            ),
            ("t1_refund_pending", Note::T1Pending(None)),
            (
                "t1_refund_pending:WrongPhase/x",
                Note::T1Pending(Some("WrongPhase/x".into())),
            ),
            ("judge_not_accepted", Note::JudgeNotAccepted(None)),
            (
                "judge_not_accepted:E_SEND_REFUSED",
                Note::JudgeNotAccepted(Some("E_SEND_REFUSED".into())),
            ),
            ("ruling_after_refund_request", Note::RulingAfterRefund),
            ("completed_after_refund_request", Note::CompletedAfterRefund),
            (
                "outcome_pending:ruled",
                Note::OutcomePending("ruled".into()),
            ),
            ("outcome_unread", Note::OutcomeUnread),
            ("not_opened:ready", Note::NotOpened("ready".into())),
            (
                "operator_check:lapsed",
                Note::OperatorCheck("lapsed".into()),
            ),
            (
                "refund_waits_dispute:disputed",
                Note::RefundWaitsDispute("disputed".into()),
            ),
            ("sending_off", Note::SendingOff),
            ("found_without_receipt", Note::FoundWithoutReceipt),
            ("no_credential", Note::NoCredential),
            ("claim_not_sent", Note::ClaimNotSent),
            ("refund_not_sent", Note::RefundNotSent),
            ("confirm_sent", Note::ConfirmSent),
            ("refund_sent", Note::RefundSent),
            ("refund_stuck", Note::RefundStuck),
            ("refund_owed", Note::RefundOwed),
            ("refund_unread", Note::RefundUnread),
            ("expired", Note::Other("expired".into())),
            ("eravon_misuse bad", Note::Other("eravon_misuse bad".into())),
            (
                "delivery file: PermissionDenied",
                Note::Other("delivery file: PermissionDenied".into()),
            ),
            // Odd forms stay text and read back unchanged.
            (
                "release_pending:",
                Note::ReleasePending(Some(String::new())),
            ),
            ("release_pendingx", Note::Other("release_pendingx".into())),
            ("outcome_pending", Note::Other("outcome_pending".into())),
        ]
    }

    #[test]
    fn old_notes_read_back_unchanged() {
        for (text, note) in written() {
            assert_eq!(Note::from(text), note, "{text}");
            assert_eq!(note.to_string(), text);
            let json = serde_json::to_string(&note).unwrap();
            assert_eq!(json, serde_json::to_string(text).unwrap());
            assert_eq!(serde_json::from_str::<Note>(&json).unwrap(), note);
        }
    }

    #[test]
    fn queue_takes_the_pending_phases() {
        let queued: Vec<String> = written()
            .into_iter()
            .filter(|(_, n)| n.needs_operator())
            .map(|(t, _)| t.to_string())
            .collect();
        assert_eq!(
            queued,
            [
                "release_pending",
                "release_pending:eravon_timeout",
                "t1_refund_pending",
                "t1_refund_pending:WrongPhase/x",
                "judge_not_accepted",
                "judge_not_accepted:E_SEND_REFUSED",
                "ruling_after_refund_request",
                "completed_after_refund_request",
                "refund_stuck",
                "refund_owed",
                "refund_unread",
                "release_pending:",
            ]
        );
    }
}
