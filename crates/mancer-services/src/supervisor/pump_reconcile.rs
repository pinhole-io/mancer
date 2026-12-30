use super::child::announce;
use super::*;

impl Supervisor {
    pub fn attach() -> Self {
        let (notes, inbox) = sync_channel(64);
        Self {
            shared: Arc::new(Shared {
                slots: Mutex::new(HashMap::new()),
                ports: Mutex::new(PortPool::new()),
                notes,
                inbox: Mutex::new(inbox),
            }),
            handle: tokio::runtime::Handle::current(),
        }
    }

    pub fn reconcile(&self, specs: Vec<Spec>) -> Result<(), ServiceError> {
        validate_persistent(&specs)?;
        let mut start = Vec::new();
        let mut stop = Vec::new();
        let mut promoted = Vec::new();
        {
            let mut slots = lock(&self.shared.slots);
            let mut kept = HashSet::new();
            for spec in &specs {
                if let Some((id, slot)) = slots.iter_mut().find(|(_, slot)| {
                    slot.spec.name == spec.name && slot.spec.same_process(spec) && !slot.retire
                }) {
                    let changed = slot.spec.policy != spec.policy
                        || slot.spec.max_starts != spec.max_starts
                        || slot.spec.on_crash != spec.on_crash;
                    if changed || !matches!(slot.spec.lifetime, Lifetime::Persistent) {
                        promoted.push(id.clone());
                    }
                    slot.spec.policy = spec.policy;
                    slot.spec.max_starts = spec.max_starts;
                    slot.spec.on_crash = spec.on_crash;
                    slot.spec.lifetime = Lifetime::Persistent;
                    kept.insert(id.clone());
                } else {
                    start.push(spec.clone());
                }
            }
            for (id, slot) in slots.iter() {
                let still_wanted = specs
                    .iter()
                    .any(|spec| spec.name == slot.spec.name && slot.spec.same_process(spec));
                if matches!(slot.spec.lifetime, Lifetime::Persistent)
                    && !kept.contains(id)
                    && !still_wanted
                {
                    stop.push(id.clone());
                }
            }
        }
        for id in &promoted {
            announce(&self.shared, id);
        }
        for id in stop {
            self.retire(&id);
        }
        for spec in start {
            self.launch(spec)?;
        }
        Ok(())
    }

    pub fn start_ephemeral(&self, spec: Spec) -> Result<Status, ServiceError> {
        if !matches!(spec.lifetime, Lifetime::Ephemeral { .. }) {
            return Err(message("this start is not ephemeral"));
        }
        for dep in &spec.depends_on {
            let slots = lock(&self.shared.slots);
            let present = slots
                .values()
                .any(|slot| slot.spec.name == *dep && !slot.retire);
            if !present {
                return Err(message(format!(
                    "{} depends on {dep}, which is not loaded",
                    spec.name
                )));
            }
        }
        let id = self.launch(spec)?;
        self.status(&id)
            .ok_or_else(|| message("the service did not start"))
    }

    pub fn stop(&self, id: &str) -> Result<(), ServiceError> {
        let slots = lock(&self.shared.slots);
        let Some(slot) = slots.get(id) else {
            return Err(message("unknown service"));
        };
        slot.stop.signal();
        Ok(())
    }

    /// Stops the service and blocks until its process group is gone.
    ///
    /// Call this off the runtime thread that drives the service task.
    pub fn stop_and_wait(&self, id: &str) -> Result<(), ServiceError> {
        self.stop(id)?;
        let deadline = Instant::now() + IDLE_WAIT;
        loop {
            let state = lock(&self.shared.slots).get(id).map(|slot| slot.state);
            if matches!(state, None | Some(State::Stopped | State::Failed)) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(message("the service did not stop"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Stops the service and drops its record.
    ///
    /// A stopped or failed service has no task left to reap the slot, so this
    /// removes that slot itself. A live service is retired and this waits until
    /// the task drops it.
    pub fn remove(&self, id: &str) -> Result<(), ServiceError> {
        {
            let slots = lock(&self.shared.slots);
            if !slots.contains_key(id) {
                return Err(message("unknown service"));
            }
        }
        self.retire(id);
        let deadline = Instant::now() + IDLE_WAIT;
        loop {
            if self.drop_if_idle(id) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(message("the service did not stop"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Drops a retired slot once its task has stopped, and reports a missing slot.
    pub(super) fn drop_if_idle(&self, id: &str) -> bool {
        let mut slots = lock(&self.shared.slots);
        let Some(slot) = slots.get(id) else {
            return true;
        };
        if !slot.retire || !matches!(slot.state, State::Stopped | State::Failed) {
            return false;
        }
        let port = slot.port;
        slots.remove(id);
        drop(slots);
        lock(&self.shared.ports).release(port);
        true
    }

    pub fn restart(&self, id: &str) -> Result<Status, ServiceError> {
        let spec = {
            let slots = lock(&self.shared.slots);
            slots
                .get(id)
                .map(|slot| slot.spec.clone())
                .ok_or_else(|| message("unknown service"))?
        };
        self.stop_and_wait(id)?;
        let id = self.launch(spec)?;
        self.status(&id)
            .ok_or_else(|| message("the service did not start"))
    }

    /// Changes the crash-restart policy and leaves the running process alone.
    pub fn set_restart(&self, id: &str, policy: RestartPolicy) -> Result<Status, ServiceError> {
        let status = {
            let mut slots = lock(&self.shared.slots);
            let Some(slot) = slots.get_mut(id).filter(|slot| !slot.retire) else {
                return Err(message("unknown service"));
            };
            slot.spec.policy = policy;
            status_of(id, slot)
        };
        announce(&self.shared, id);
        Ok(status)
    }

    pub fn list(&self) -> Vec<Status> {
        let slots = lock(&self.shared.slots);
        let mut rows: Vec<Status> = slots
            .iter()
            .filter(|(_, slot)| !slot.retire)
            .map(|(id, slot)| status_of(id, slot))
            .collect();
        rows.sort_by(|left, right| left.name.cmp(&right.name).then(left.id.cmp(&right.id)));
        rows
    }

    pub fn logs(&self, id: &str) -> Result<String, ServiceError> {
        let slots = lock(&self.shared.slots);
        slots
            .get(id)
            .map(|slot| slot.logs.clone())
            .ok_or_else(|| message("unknown service"))
    }

    pub fn spec(&self, id: &str) -> Result<Spec, ServiceError> {
        let slots = lock(&self.shared.slots);
        slots
            .get(id)
            .map(|slot| slot.spec.clone())
            .ok_or_else(|| message("unknown service"))
    }

    pub fn poll_notice(&self) -> Option<Notice> {
        lock(&self.shared.inbox).try_recv().ok()
    }

    /// Stops and retires ephemeral services owned by `session_id`.
    pub fn stop_session(&self, session_id: &str) {
        let ids: Vec<String> = lock(&self.shared.slots)
            .iter()
            .filter(|(_, slot)| {
                !slot.retire
                    && matches!(
                        &slot.spec.lifetime,
                        Lifetime::Ephemeral { session_id: owner } if owner == session_id
                    )
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.retire(&id);
        }
    }

    pub async fn shutdown(&self) {
        let flags: Vec<Arc<StopFlag>> = lock(&self.shared.slots)
            .values()
            .map(|slot| Arc::clone(&slot.stop))
            .collect();
        for flag in flags {
            flag.signal();
        }
        let deadline = Instant::now() + IDLE_WAIT;
        while Instant::now() < deadline {
            let busy = lock(&self.shared.slots)
                .values()
                .any(|slot| !matches!(slot.state, State::Stopped | State::Failed));
            if !busy {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    pub(super) fn retire(&self, id: &str) {
        {
            let mut slots = lock(&self.shared.slots);
            let Some(slot) = slots.get_mut(id) else {
                return;
            };
            slot.retire = true;
            slot.stop.signal();
        }
        announce(&self.shared, id);
    }

    pub(super) fn launch(&self, spec: Spec) -> Result<String, ServiceError> {
        let mut slots = lock(&self.shared.slots);
        let id = match &spec.lifetime {
            Lifetime::Persistent => spec.id(),
            Lifetime::Ephemeral { .. } => ephemeral_id(&slots, &spec.name)?,
        };
        let (port, generation, old, logs) = if let Some(slot) = slots.get(&id) {
            (
                slot.port,
                slot.generation.saturating_add(1),
                Some(Arc::clone(&slot.stop)),
                slot.logs.clone(),
            )
        } else {
            (lock(&self.shared.ports).alloc()?, 1, None, String::new())
        };
        let stop = Arc::new(StopFlag::new());
        slots.insert(
            id.clone(),
            Slot {
                spec: spec.clone(),
                port,
                state: State::Starting,
                logs,
                generation,
                retire: false,
                stop: Arc::clone(&stop),
            },
        );
        drop(slots);
        if let Some(old) = old {
            old.signal();
        }
        let task_id = id.clone();
        let shared = Arc::clone(&self.shared);
        self.handle.spawn(async move {
            supervise(shared, task_id, generation, stop).await;
        });
        announce(&self.shared, &id);
        Ok(id)
    }

    pub(super) fn status(&self, id: &str) -> Option<Status> {
        lock(&self.shared.slots)
            .get(id)
            .map(|slot| status_of(id, slot))
    }
}

pub(super) struct Pumps {
    pub(super) rx: tokio::sync::mpsc::Receiver<String>,
    pub(super) tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Pumps {
    pub(super) async fn recv(&mut self) -> Option<String> {
        self.rx.recv().await
    }
}
