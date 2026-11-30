//! Transport-neutral pending client operations. The waiter owns retirement;
//! dropping a future, timeout, cancellation and shutdown cannot leak a slot.
//!
//! While the client asks the person about a request (an approval card),
//! its deadline is paused: an open question never times out
//! (docs/features/shell-hosted-engines/spec.md, FR-9). When the person has
//! answered, the request gets its full deadline again.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

const MAX_PENDING: usize = 64;
pub(crate) const MAX_TIMEOUT_MS: u64 = 60_000;

type Reply = Result<Value, String>;
type Pending = HashMap<String, Option<oneshot::Sender<Reply>>>;

#[derive(Clone, Default)]
pub(crate) struct ClientRequestBroker {
    pending: Arc<Mutex<Pending>>,
    /// Whether the client is asking the person about each pending request.
    waiting: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
}

pub(crate) struct ClientRequest {
    broker: ClientRequestBroker,
    pub(crate) id: String,
    receiver: oneshot::Receiver<Reply>,
    waiting: watch::Receiver<bool>,
}

impl ClientRequestBroker {
    pub(crate) fn register(&self) -> Result<ClientRequest, String> {
        let mut pending = self.pending.lock().expect("client request broker poisoned");
        if pending.len() >= MAX_PENDING {
            return Err("too many pending client requests".into());
        }
        // Never reuse caller IDs or method names: a late response must not
        // resolve a subsequent operation, even for the same method.
        let id = format!("native:{}", uuid::Uuid::new_v4());
        let (sender, receiver) = oneshot::channel();
        pending.insert(id.clone(), Some(sender));
        let (asking, waiting) = watch::channel(false);
        self.waiting
            .lock()
            .expect("client request broker poisoned")
            .insert(id.clone(), asking);
        Ok(ClientRequest {
            broker: self.clone(),
            id,
            receiver,
            waiting,
        })
    }

    pub(crate) fn resolve(&self, id: &str, reply: Reply) -> bool {
        self.pending
            .lock()
            .expect("client request broker poisoned")
            .get_mut(id)
            .and_then(Option::take)
            .is_some_and(|sender| sender.send(reply).is_ok())
    }

    /// The client says the person is (or is no longer) being asked about
    /// request `id`. `false`: no such pending request.
    pub(crate) fn set_waiting(&self, id: &str, waiting: bool) -> bool {
        self.waiting
            .lock()
            .expect("client request broker poisoned")
            .get(id)
            .map(|asking| {
                asking.send_replace(waiting);
            })
            .is_some()
    }

    pub(crate) fn cancel_all(&self) {
        self.pending
            .lock()
            .expect("client request broker poisoned")
            .clear();
        self.waiting
            .lock()
            .expect("client request broker poisoned")
            .clear();
    }
}

impl ClientRequest {
    /// The reply, unless `cancel` fires or `timeout` passes. Time while the
    /// client is asking the person does not count; after it the full
    /// `timeout` starts again.
    pub(crate) async fn wait(mut self, timeout: Duration, cancel: &CancellationToken) -> Reply {
        let mut deadline = tokio::time::Instant::now() + timeout;
        loop {
            let asking = *self.waiting.borrow_and_update();
            let expiry = async {
                if asking {
                    std::future::pending::<()>().await
                } else {
                    tokio::time::sleep_until(deadline).await
                }
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err("client request cancelled".into()),
                result = &mut self.receiver => {
                    return result.unwrap_or_else(|_| Err("client request broker closed".into()))
                }
                changed = self.waiting.changed() => {
                    if changed.is_err() {
                        // The broker forgot the request (shut down): its reply
                        // channel says so on the next turn.
                        return (&mut self.receiver).await.unwrap_or_else(|_| Err("client request broker closed".into()));
                    }
                    if asking && !*self.waiting.borrow() {
                        deadline = tokio::time::Instant::now() + timeout;
                    }
                }
                _ = expiry => return Err("client request timed out".into()),
            }
        }
    }
}

impl Drop for ClientRequest {
    fn drop(&mut self) {
        self.broker
            .pending
            .lock()
            .expect("client request broker poisoned")
            .remove(&self.id);
        self.broker
            .waiting
            .lock()
            .expect("client request broker poisoned")
            .remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bounded_admission_drop_and_duplicate_replies() {
        let broker = ClientRequestBroker::default();
        let requests: Vec<_> = (0..MAX_PENDING)
            .map(|_| broker.register().unwrap())
            .collect();
        assert!(broker.register().is_err());
        let id = requests[0].id.clone();
        assert!(broker.resolve(&id, Ok(Value::Null)));
        assert!(!broker.resolve(&id, Ok(Value::Null)));
        assert!(
            broker.register().is_err(),
            "resolved but unconsumed requests still own slots"
        );
        drop(requests);
        assert!(broker.pending.lock().unwrap().is_empty());
        assert!(!broker.resolve(&id, Ok(Value::Null)));
        assert!(broker.register().is_ok());
    }

    // docs/features/shell-hosted-engines/spec.md, FR-9: an open question
    // never times out. The person's time on an approval card does not count
    // against the call's deadline; once they answer, the deadline starts again.
    #[tokio::test]
    async fn waiting_for_the_person_pauses_the_deadline() {
        let broker = ClientRequestBroker::default();
        let request = broker.register().unwrap();
        let id = request.id.clone();
        let task = tokio::spawn(async move {
            request
                .wait(Duration::from_millis(200), &CancellationToken::new())
                .await
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(broker.set_waiting(&id, true), "a pending request");
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(!task.is_finished(), "still waiting for the person");
        assert!(broker.set_waiting(&id, false));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(broker.resolve(&id, Ok(Value::from(7))));
        assert_eq!(task.await.unwrap().unwrap(), Value::from(7));
        assert!(!broker.set_waiting(&id, true), "a finished request is gone");

        // After the person answered, the deadline applies again.
        let request = broker.register().unwrap();
        let id = request.id.clone();
        let task = tokio::spawn(async move {
            request
                .wait(Duration::from_millis(200), &CancellationToken::new())
                .await
        });
        assert!(broker.set_waiting(&id, true));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(broker.set_waiting(&id, false));
        let answer = task.await.unwrap();
        assert!(answer.unwrap_err().contains("timed out"));
        assert!(broker.waiting.lock().unwrap().is_empty(), "nothing kept");
    }

    #[tokio::test]
    async fn timeout_cancellation_shutdown_and_aborted_wait_retire() {
        let broker = ClientRequestBroker::default();
        let cancel = CancellationToken::new();
        let request = broker.register().unwrap();
        let id = request.id.clone();
        assert!(request
            .wait(Duration::from_millis(1), &cancel)
            .await
            .unwrap_err()
            .contains("timed out"));
        assert!(!broker.resolve(&id, Ok(Value::Null)));
        assert!(broker.pending.lock().unwrap().is_empty());

        let request = broker.register().unwrap();
        cancel.cancel();
        assert!(request
            .wait(Duration::from_secs(1), &cancel)
            .await
            .unwrap_err()
            .contains("cancelled"));
        assert!(broker.pending.lock().unwrap().is_empty());

        let request = broker.register().unwrap();
        broker.cancel_all();
        assert!(request
            .wait(Duration::from_secs(1), &CancellationToken::new())
            .await
            .unwrap_err()
            .contains("closed"));
        let request = broker.register().unwrap();
        let id = request.id.clone();
        let task = tokio::spawn(async move {
            request
                .wait(Duration::from_secs(60), &CancellationToken::new())
                .await
        });
        task.abort();
        let _ = task.await;
        assert!(broker.pending.lock().unwrap().is_empty());
        assert!(!broker.resolve(&id, Ok(Value::Null)));
    }
}
