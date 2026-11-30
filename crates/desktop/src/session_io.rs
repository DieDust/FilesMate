//! On-demand private snapshot I/O. Delivery and drop share a brief gate; never block on a full GUI queue.
use fm_contracts::{Ticket, ViewMemory};
use fm_settings::{SessionRepository, ViewReference};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender, TrySendError},
};
pub enum Request {
    Save {
        ticket: Ticket,
        request: u64,
        memory: ViewMemory,
    },
    Load {
        ticket: Ticket,
        request: u64,
        reference: ViewReference,
    },
}
pub enum Reply {
    Saved {
        ticket: Ticket,
        request: u64,
        result: Result<ViewReference, String>,
    },
    Loaded {
        ticket: Ticket,
        request: u64,
        result: Result<ViewMemory, String>,
    },
}
pub struct Client {
    tx: SyncSender<Request>,
    pub rx: Receiver<Reply>,
    repo: SessionRepository,
    stop: Arc<AtomicBool>,
    delivery: Arc<Mutex<()>>,
}
impl Client {
    pub fn start(repo: SessionRepository) -> Result<Self, String> {
        let (tx, requests) = mpsc::sync_channel::<Request>(4);
        let (events, rx) = mpsc::sync_channel(4);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let delivery = Arc::new(Mutex::new(()));
        let worker_gate = delivery.clone();
        let worker_repo = repo.clone();
        std::thread::Builder::new()
            .name("fm-session-io".into())
            .spawn(move || {
                while let Ok(request) = requests.recv() {
                    if worker_stop.load(Ordering::Acquire) {
                        break;
                    }
                    let mut reply = match request {
                        Request::Save {
                            ticket,
                            request,
                            memory,
                        } => Reply::Saved {
                            ticket,
                            request,
                            result: worker_repo.save(&memory, request),
                        },
                        Request::Load {
                            ticket,
                            request,
                            reference,
                        } => Reply::Loaded {
                            ticket,
                            request,
                            result: worker_repo.load(&reference),
                        },
                    };
                    loop {
                        let Ok(gate) = worker_gate.lock() else {
                            return;
                        };
                        if worker_stop.load(Ordering::Acquire) {
                            if let Reply::Saved { request, .. } = reply {
                                worker_repo.release(request);
                            }
                            return;
                        }
                        match events.try_send(reply) {
                            Ok(()) => break,
                            Err(TrySendError::Full(value)) => reply = value,
                            Err(TrySendError::Disconnected(value)) => {
                                if let Reply::Saved { request, .. } = value {
                                    worker_repo.release(request);
                                }
                                return;
                            }
                        }
                        drop(gate);
                        std::thread::park_timeout(std::time::Duration::from_millis(5));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            tx,
            rx,
            repo,
            stop,
            delivery,
        })
    }
    pub fn release_pin(&self, request:u64) { self.repo.release(request); }
    pub fn send(&self, request: Request) -> Result<(), String> {
        self.tx.try_send(request).map_err(|e| match e {
            TrySendError::Full(_) => fm_settings::localization::tr("会话I/O队列已满，本次尚未保存").into(),
            TrySendError::Disconnected(_) => fm_settings::localization::tr("会话I/O后台已退出，本次尚未保存").into(),
        })
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        if let Ok(_gate) = self.delivery.lock() {
            self.stop.store(true, Ordering::Release);
            for reply in self.rx.try_iter() {
                if let Reply::Saved { request, .. } = reply {
                    self.repo.release(request);
                }
            }
        }
    }
}
