//! Self-updater check, download, install, skip, and retry actions.

use super::*;

impl AppState {
    pub fn check_for_update(&self, quiet: bool) {
        let cur = self.update_state.get_untracked();
        if cur.is_busy() {
            if !quiet {
                self.update_sheet_open.set(true);
            }
            return;
        }
        if !self.network_online.get() && self.runtime_available {
            if !quiet {
                self.show_toast(self.t_untracked("update.offlineToast"));
            }
            return;
        }
        if !quiet {
            self.update_sheet_open.set(true);
        }
        let fallback_flag = Arc::new(AtomicBool::new(false));
        let fallback_watch = fallback_flag.clone();
        self.update_state.set(UpdateState::Checking {
            used_fallback: false,
        });
        let locale_tag = self.locale_untracked().bcp47().to_owned();
        let st_poll = self.clone();
        let done_flag = Arc::new(AtomicBool::new(false));
        let done_watch = done_flag.clone();
        self.spawn_app(async move {
            while !done_watch.load(Ordering::Acquire) {
                timer(Duration::from_millis(180)).await;
                if fallback_watch.load(Ordering::Acquire)
                    && matches!(
                        st_poll.update_state.get_untracked(),
                        UpdateState::Checking {
                            used_fallback: false
                        }
                    )
                {
                    st_poll.update_state.set(UpdateState::Checking {
                        used_fallback: true,
                    });
                }
            }
        });
        let st = self.clone();
        self.spawn_app(async move {
            let res = blocking(move || {
                crate::updater::check_for_update(&locale_tag, &fallback_flag)
            })
            .await;
            done_flag.store(true, Ordering::Release);
            let now_ts = chrono::Utc::now().timestamp();
            match res {
                Ok(Ok(crate::updater::CheckOutcome::Unavailable)) => {
                    st.update_state.set(UpdateState::Unavailable);
                    if !quiet {
                        st.show_toast(st.t_untracked("update.unavailable"));
                    }
                }
                Ok(Ok(crate::updater::CheckOutcome::UpToDate { channel })) => {
                    st.last_update_check_ts.set(Some(now_ts));
                    st.save_settings();
                    st.update_pending.borrow_mut().take();
                    st.update_state.set(UpdateState::UpToDate { channel });
                    if !quiet {
                        let ver = crate::updater::display_version();
                        st.show_toast(st.tf_untracked("update.upToDateToast", &[("ver", ver)]));
                    }
                }
                Ok(Ok(crate::updater::CheckOutcome::Available(pending))) => {
                    st.last_update_check_ts.set(Some(now_ts));
                    st.save_settings();
                    let version = pending.version.clone();
                    let notes = pending.notes.clone();
                    let size = pending.size;
                    let channel = pending.channel;
                    let can_install = pending.can_install;
                    let download_url = pending.url.clone();
                    *st.update_pending.borrow_mut() = Some(pending);
                    st.update_state.set(UpdateState::Available {
                        version: version.clone(),
                        notes,
                        size,
                        channel,
                        can_install,
                        download_url,
                    });
                    if quiet {
                        let skipped = st.skipped_update_version.get_untracked();
                        if skipped.as_deref() != Some(version.as_str()) {
                            st.show_toast(
                                st.tf_untracked("update.availableToast", &[("ver", &version)]),
                            );
                        }
                    } else {
                        st.update_sheet_open.set(true);
                    }
                }
                Ok(Err(err)) => {
                    let msg = crate::updater::localize_error(st.locale_untracked(), &err.raw);
                    st.update_state.set(UpdateState::Failed {
                        stage: err.stage,
                        message: msg,
                        retryable: err.retryable,
                        download_url: None,
                    });
                }
                Err(err) => {
                    let msg =
                        crate::updater::localize_error(st.locale_untracked(), &err.to_string());
                    st.update_state.set(UpdateState::Failed {
                        stage: UpdateFailureStage::Check,
                        message: msg,
                        retryable: true,
                        download_url: None,
                    });
                }
            }
        });
    }

    pub fn open_update_sheet_or_check(&self) {
        match self.update_state.get_untracked() {
            UpdateState::Idle => self.check_for_update(false),
            _ => self.update_sheet_open.set(true),
        }
    }

    pub fn start_update_download(&self) {
        let Some(pending) = self.update_pending.borrow().clone() else {
            self.check_for_update(false);
            return;
        };
        if self.update_state.get_untracked().is_busy() {
            self.update_sheet_open.set(true);
            return;
        }
        if !self.network_online.get() && self.runtime_available {
            self.show_toast(self.t_untracked("update.offlineToast"));
            return;
        }
        let dl_gen = self.update_download_gen.get().wrapping_add(1);
        self.update_download_gen.set(dl_gen);
        let cancel = Arc::new(AtomicBool::new(false));
        *self.update_cancel.borrow_mut() = Some(cancel.clone());
        let progress = Arc::new(crate::updater::DownloadProgress::with_cancel(
            cancel,
            pending.size,
        ));
        let version = pending.version.clone();
        let notes = pending.notes.clone();
        let channel = pending.channel;
        let fallback_url = pending.url.clone();
        let total_hint = pending.size.unwrap_or(0);
        let locale_tag = self.locale_untracked().bcp47().to_owned();

        self.update_state.set(UpdateState::Downloading {
            version: version.clone(),
            received: 0,
            total: total_hint,
            speed_bps: 0,
            channel,
            resuming: false,
            fallback_to_github: false,
        });

        let st_tick = self.clone();
        let prog_tick = progress.clone();
        let ver_tick = version.clone();
        self.spawn_app(async move {
            let mut last_bytes = 0u64;
            let mut last_at = Instant::now();
            let mut smooth_bps = 0f64;
            while !prog_tick.done.load(Ordering::Acquire) {
                timer(Duration::from_millis(120)).await;
                if st_tick.update_download_gen.get() != dl_gen {
                    break;
                }
                if prog_tick.done.load(Ordering::Acquire) {
                    break;
                }
                if prog_tick.verifying.load(Ordering::Acquire) {
                    st_tick.update_state.set(UpdateState::Verifying {
                        version: ver_tick.clone(),
                    });
                    continue;
                }
                let received = prog_tick.received.load(Ordering::Relaxed);
                let total = prog_tick.total.load(Ordering::Relaxed);
                let now = Instant::now();
                let dt = now.duration_since(last_at).as_secs_f64();
                if dt >= 0.25 {
                    let delta = received.saturating_sub(last_bytes);
                    let inst = (delta as f64) / dt;
                    smooth_bps = if smooth_bps <= 0.0 {
                        inst
                    } else {
                        smooth_bps * 0.65 + inst * 0.35
                    };
                    last_bytes = received;
                    last_at = now;
                }
                st_tick.update_state.set(UpdateState::Downloading {
                    version: ver_tick.clone(),
                    received,
                    total,
                    speed_bps: smooth_bps.round() as u64,
                    channel,
                    resuming: prog_tick.resuming.load(Ordering::Acquire),
                    fallback_to_github: prog_tick.fallback_to_github.load(Ordering::Acquire),
                });
            }
        });

        let st = self.clone();
        let prog_work = progress.clone();
        self.spawn_app(async move {
            let pending_work = pending.clone();
            let res = blocking(move || {
                crate::updater::download_and_stage(&pending_work, &locale_tag, &prog_work)
            })
            .await;
            progress.done.store(true, Ordering::Release);
            if st.update_download_gen.get() != dl_gen {
                return;
            }
            *st.update_cancel.borrow_mut() = None;
            match res {
                Ok(Ok(None)) => {
                    st.update_state.set(UpdateState::Available {
                        version: pending.version,
                        notes: pending.notes,
                        size: pending.size,
                        channel: pending.channel,
                        can_install: pending.can_install,
                        download_url: pending.url,
                    });
                }
                Ok(Ok(Some(staged_path))) => {
                    let staged_str = staged_path.to_string_lossy().into_owned();
                    let size = pending.size;
                    let used_channel = if progress.fallback_to_github.load(Ordering::Acquire) {
                        UpdateChannel::GitHub
                    } else {
                        channel
                    };
                    st.update_state.set(UpdateState::ReadyToInstall {
                        version: version.clone(),
                        staged_path: staged_str,
                        size,
                        channel: used_channel,
                        notes,
                    });
                    if st.update_sheet_open.get_untracked() {
                        st.install_staged_update();
                    } else {
                        st.show_toast(st.tf_untracked("update.readyToast", &[("ver", &version)]));
                    }
                }
                Ok(Err(err)) => {
                    let msg = crate::updater::localize_error(st.locale_untracked(), &err.raw);
                    st.update_state.set(UpdateState::Failed {
                        stage: err.stage,
                        message: msg,
                        retryable: err.retryable,
                        download_url: Some(fallback_url),
                    });
                }
                Err(err) => {
                    let msg =
                        crate::updater::localize_error(st.locale_untracked(), &err.to_string());
                    st.update_state.set(UpdateState::Failed {
                        stage: UpdateFailureStage::Download,
                        message: msg,
                        retryable: true,
                        download_url: Some(fallback_url),
                    });
                }
            }
        });
    }

    pub fn cancel_update_download(&self) {
        if let Some(flag) = self.update_cancel.borrow_mut().take() {
            flag.store(true, Ordering::Release);
        }
        self.update_download_gen
            .set(self.update_download_gen.get().wrapping_add(1));
        if let Some(pending) = self.update_pending.borrow().clone() {
            self.update_state.set(UpdateState::Available {
                version: pending.version,
                notes: pending.notes,
                size: pending.size,
                channel: pending.channel,
                can_install: pending.can_install,
                download_url: pending.url,
            });
            self.show_toast(self.t_untracked("update.downloadCancelledToast"));
        } else {
            self.update_state.set(UpdateState::Idle);
        }
    }

    pub fn install_staged_update(&self) {
        let (version, staged_path, size, channel, notes) = match self.update_state.get_untracked() {
            UpdateState::ReadyToInstall {
                version,
                staged_path,
                size,
                channel,
                notes,
            }
            | UpdateState::PermissionRequired {
                version,
                staged_path,
                size,
                channel,
                notes,
            }
            | UpdateState::InstallerLaunched {
                version,
                staged_path,
                size,
                channel,
                notes,
            } => (version, staged_path, size, channel, notes),
            _ => return,
        };
        self.update_state.set(UpdateState::Installing {
            version: version.clone(),
        });
        let st = self.clone();
        let fallback_url = self
            .update_pending
            .borrow()
            .as_ref()
            .map(|p| p.url.clone());
        self.spawn_app(async move {
            let path = PathBuf::from(&staged_path);
            let res = blocking(move || crate::updater::launch_installer(&path)).await;
            match res {
                Ok(Ok(crate::updater::InstallOutcome::Launched)) => {
                    st.update_state.set(UpdateState::InstallerLaunched {
                        version,
                        staged_path,
                        size,
                        channel,
                        notes,
                    });
                }
                Ok(Ok(crate::updater::InstallOutcome::PermissionRequired)) => {
                    st.update_state.set(UpdateState::PermissionRequired {
                        version,
                        staged_path,
                        size,
                        channel,
                        notes,
                    });
                }
                Ok(Err(err)) => {
                    let msg = crate::updater::localize_error(st.locale_untracked(), &err.raw);
                    st.update_state.set(UpdateState::Failed {
                        stage: err.stage,
                        message: msg,
                        retryable: err.retryable,
                        download_url: fallback_url,
                    });
                }
                Err(err) => {
                    let msg =
                        crate::updater::localize_error(st.locale_untracked(), &err.to_string());
                    st.update_state.set(UpdateState::Failed {
                        stage: UpdateFailureStage::Install,
                        message: msg,
                        retryable: true,
                        download_url: fallback_url,
                    });
                }
            }
        });
    }

    pub fn open_install_permission_settings(&self) {
        if let Err(err) = crate::updater::open_install_permission_settings() {
            let msg = crate::updater::localize_error(self.locale_untracked(), &err);
            self.show_toast(msg);
        }
    }

    pub fn recheck_install_permission_and_install(&self) {
        if crate::updater::can_request_package_installs() {
            self.install_staged_update();
        } else {
            self.show_toast(self.t_untracked("update.permissionStillDenied"));
        }
    }

    pub fn skip_current_update(&self) {
        let ver = match self.update_state.get_untracked() {
            UpdateState::Available { version, .. } => Some(version),
            _ => self
                .update_pending
                .borrow()
                .as_ref()
                .map(|p| p.version.clone()),
        };
        if let Some(version) = ver {
            self.skipped_update_version.set(Some(version.clone()));
            self.save_settings();
            self.update_sheet_open.set(false);
            self.show_toast(self.tf_untracked("update.skippedToast", &[("ver", &version)]));
        } else {
            self.update_sheet_open.set(false);
        }
    }

    pub fn clear_skipped_update(&self) {
        if self.skipped_update_version.get_untracked().is_none() {
            return;
        }
        self.skipped_update_version.set(None);
        self.save_settings();
        self.show_toast(self.t_untracked("update.clearedSkippedToast"));
    }


    pub fn remind_update_later(&self) {
        self.update_sheet_open.set(false);
    }

    pub fn retry_update_stage(&self, stage: UpdateFailureStage) {
        match stage {
            UpdateFailureStage::Check => self.check_for_update(false),
            UpdateFailureStage::Download | UpdateFailureStage::Verify => {
                if self.update_pending.borrow().is_some() {
                    self.start_update_download();
                } else {
                    self.check_for_update(false);
                }
            }
            UpdateFailureStage::Install => {
                if self.update_pending.borrow().is_some() {
                    self.start_update_download();
                } else {
                    self.check_for_update(false);
                }
            }
        }
    }

    pub fn open_update_url(&self, url: &str) {
        let url = url.to_owned();
        if self.runtime_available {
            self.spawn_app(async move {
                let _ = open_url(url).await;
            });
        }
    }

}
