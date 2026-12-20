//! GPUI executor and window lifetime only. Algorithms run in quota-app.
use super::*;
impl Deck {
    pub(super) fn analyzed(
        &self,
        provider: &str,
        meter: &Meter,
        previous: bool,
    ) -> Option<&Analysis> {
        self.analysis.get(provider)?.iter().find(|a| {
            let m = &a.facts.meter;
            a.facts.span.previous == previous
                && m.id == meter.id
                && m.reset_at == meter.reset_at
                && m.period_ms == meter.period_ms
        })
    }

    pub(super) fn rebuild_analysis(&mut self, cx: &mut Context<Self>) {
        self.analysis_revision = self.analysis_revision.wrapping_add(1);
        let revision = self.analysis_revision;
        let at = now();
        let codex = self.dataset.clone();
        let suppliers = self.extra_history.datasets();
        let options = Options {
            mode: if self.shell.rate_chart {
                self.mode
            } else {
                Mode::Off
            },
            weighted: self.shell.weighted,
            previous: false,
            weekly_offset: None,
            interval_minutes: self.shell.refresh_minutes,
            smooth_minutes: self.shell.smooth_minutes,
        };
        let task = cx.background_executor().spawn(async move {
            let mut result = HashMap::new();
            result.insert("codex".to_owned(), codex.analyze(at, options));
            for (id, dataset) in suppliers {
                result.insert(
                    id,
                    dataset.analyze(
                        at,
                        Options {
                            previous: false,
                            ..options
                        },
                    ),
                );
            }
            result
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |view, cx| {
                if view.analysis_revision == revision {
                    view.analysis = result;
                    view.chart_hover = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn start_analysis_clock(&self, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            loop {
                executor.timer(Duration::from_secs(60)).await;
                if view
                    .update(cx, |view, cx| {
                        if !view.busy {
                            view.rebuild_analysis(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    // A request started with the old authorization must not repopulate the new session.
    pub(super) fn invalidate_supplier(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(lease) = self.collector.active() { lease.forget(id); }
        self.supplier_revision = self.supplier_revision.wrapping_add(1);
        self.analysis_revision = self.analysis_revision.wrapping_add(1);
        self.analysis.remove(id);
        self.extra_history.remove(id);
        self.suppliers.retain(|s| s.meta["id"] != id);
        self.chart_hover = None;
        self.request_refresh(cx);
        cx.notify();
    }

    fn apply_suppliers(&mut self, mut items: Vec<Supplier>, minutes: u64) {
        self.extra_history
            .retain(|id| items.iter().any(|item| item.meta["id"] == id));
        for item in &mut items {
            let mut samples = item.samples.take();
            self.extra_history.record_with_samples(
                &item.meta,
                &item.provider,
                minutes,
                samples.as_deref_mut(),
            );
        }
        self.suppliers = items;
    }
    pub(super) fn request_refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_with_intent(false, cx);
    }
    pub(super) fn refresh_with_intent(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if self.smoke || self.fixture {
            return;
        }
        if self.busy {
            self.refresh_queued = true;
            return;
        }
        if self.runtime.is_none() {
            self.runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .ok();
        }
        let Some(rt) = &self.runtime else {
            self.issue = Some("无法启动额度查询");
            cx.notify();
            return;
        };
        self.busy = true;
        self.next_refresh_at = None;
        self.issue = None;
        let extras = self.extras.clone();
        let interval = self.shell.refresh_minutes;
        let supplier_revision = self.supplier_revision;
        let task = rt.spawn(quota_app::refresh::all(self.collector.clone(), extras, profile(), interval, automatic));
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or(Err("额度查询已中止"));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok((snapshot, suppliers)) => {
                        if supplier_revision == this.supplier_revision {
                            if (this.snapshot["observer"] == true) != (snapshot.display["observer"] == true) {
                                this.extra_history = Suppliers::default();
                            }
                            let minutes = snapshot.display["sampleMinutes"].as_u64().unwrap_or(interval);
                            this.apply_suppliers(suppliers, minutes);
                        }
                        this.display_scope = snapshot.report_owner.as_ref().and_then(|owner| owner.display_key());
                        this.display_owner = snapshot.report_owner;
                        this.dataset = snapshot.dataset;
                        this.snapshot = Arc::new(snapshot.display);
                        this.analysis.clear();
                        this.rebuild_analysis(cx);
                    }
                    Err(e) => {
                        if this.snapshot["observer"] == true {
                            this.extra_history = Suppliers::default();
                            this.suppliers.clear();
                            this.analysis.clear();
                            this.display_scope = None;
                            this.display_owner = None;
                            this.dataset = Arc::new(Dataset::codex(&Value::Null));
                            this.snapshot = Arc::new(serde_json::json!({"observer":true}));
                        }
                        this.issue = Some(e);
                    }
                }
                this.update_tray_tooltip();
                if this.refresh_queued {
                    this.refresh_queued = false;
                    this.request_refresh(cx);
                } else {
                    this.next_refresh_at =
                        Some(now().saturating_add(this.refresh_delay()));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
