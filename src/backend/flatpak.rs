use cosmic::widget;
use futures::StreamExt;
use libflatpak::{
    Installation, Ref, RefKind, Remote, Transaction, gio::Cancellable, glib, prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    error::Error,
    fmt::Write,
    fs, ptr,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use super::{Backend, Cancel, Package, Refresh};
use crate::storage::{Step, Usage};
use crate::{
    AppId, AppInfo, AppUrl, AppstreamCache, Operation, OperationKind, RepositoryRemoveError,
};

#[derive(Debug)]
pub struct Flatpak {
    user: bool,
    appstream_caches: Vec<AppstreamCache>,
}

/// A few threads that give way to everything else, for work that nobody waits for
fn background_pool() -> Option<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(3)
        .thread_name(|i| format!("background-{i}"))
        .start_handler(|_| {
            // SAFETY: only changes the priority of the calling thread, which is what 0 stands for on Linux
            unsafe {
                libc::setpriority(libc::PRIO_PROCESS as _, 0, 10);
            }
        })
        .build()
        .inspect_err(|err| log::warn!("failed to start background threads: {}", err))
        .ok()
}

impl Flatpak {
    fn installation(&self) -> Result<Installation, glib::Error> {
        if self.user {
            Installation::new_user(Cancellable::NONE)
        } else {
            Installation::new_system(Cancellable::NONE)
        }
    }

    fn source_id(&self, remote_name: &str) -> String {
        if self.user {
            remote_name.to_string()
        } else {
            format!("{remote_name} (system)")
        }
    }

    pub fn new(user: bool, locale: &str) -> Result<Self, Box<dyn Error>> {
        let mut this = Self {
            user,
            appstream_caches: Vec::new(),
        };

        let inst = this.installation()?;
        for remote in inst.list_remotes(Cancellable::NONE)? {
            let Some(remote_name) = remote.name() else {
                log::warn!("remote {:?} missing name", remote);
                continue;
            };
            let source_id = this.source_id(&remote_name);

            let appstream_dir = match remote.appstream_dir(None).and_then(|x| x.path()) {
                Some(some) => some,
                None => {
                    log::warn!("remote {:?} missing appstream dir", remote);
                    continue;
                }
            };

            // Only wait for the network if there is nothing to show yet. Old metadata is refreshed later, see
            // `is_older_than`.
            let update_appstream = !appstream_dir.is_dir();
            if update_appstream && !remote.is_disabled() {
                log::info!("updating appstream data for remote {:?}", remote);
                match inst.update_appstream_sync(&remote_name, None, Cancellable::NONE) {
                    Ok(()) => {}
                    Err(err) => {
                        log::warn!(
                            "failed to update appstream data for remote {:?}: {}",
                            remote,
                            err
                        );
                    }
                }
            }

            let mut paths = Vec::new();
            let xml_gz_path = appstream_dir.join("appstream.xml.gz");
            if xml_gz_path.is_file() {
                paths.push(xml_gz_path);
            } else {
                let xml_path = appstream_dir.join("appstream.xml");
                if xml_path.is_file() {
                    paths.push(xml_path);
                }
            }

            let mut icons_paths = Vec::new();
            let icons_path = appstream_dir.join("icons");
            if icons_path.is_dir() {
                match icons_path.into_os_string().into_string() {
                    Ok(ok) => icons_paths.push(ok),
                    Err(os_string) => {
                        log::error!("failed to convert {:?} to string", os_string)
                    }
                }
            }

            let source_name = match remote.title() {
                Some(title) => this.source_id(&title),
                None => source_id.clone(),
            };
            this.appstream_caches.push(AppstreamCache::new(
                source_id,
                source_name,
                paths,
                icons_paths,
                locale,
            ));
        }

        // We don't store the installation because it is not Send
        Ok(this)
    }

    fn ref_to_package<R: InstalledRefExt + RefExt>(&self, r: &R) -> Option<Package> {
        let id_raw = r.name()?;
        let id = AppId::new(&id_raw);
        let origin = r.origin()?;
        for appstream_cache in self.appstream_caches.iter() {
            if appstream_cache.source_id != self.source_id(&origin) {
                // Only show items from correct cache
                continue;
            }

            //TODO: better matching of .desktop suffix
            let info = match appstream_cache.infos.get(&id) {
                Some(some) => some,
                None => continue,
            };

            let mut extra = HashMap::new();
            if let Some(arch) = r.arch() {
                extra.insert("arch".to_string(), arch.to_string());
            }
            if let Some(branch) = r.branch() {
                extra.insert("branch".to_string(), branch.to_string());
            }

            return Some(Package {
                id: id.clone(),
                icon: appstream_cache.icon(info),
                info: info.clone(),
                version: r.appdata_version().unwrap_or_default().to_string(),
                extra,
            });
        }

        log::debug!("failed to find info for {:?} from {}", id, origin);
        None
    }

    fn refs_to_packages<R: InstalledRefExt + RefExt>(&self, rs: Vec<R>) -> Vec<Package> {
        let mut packages = Vec::new();
        let mut system_packages = Vec::new();
        for r in rs {
            match self.ref_to_package(&r) {
                Some(package) => {
                    packages.push(package);
                }
                None => {
                    system_packages.push((
                        r.format_ref().unwrap_or_default().to_string(),
                        r.appdata_version()
                            .or(r.branch())
                            .unwrap_or_default()
                            .to_string(),
                    ));
                }
            }
        }

        if !system_packages.is_empty() {
            //TODO: use correct appstream cache, or do not bother to specify it
            let appstream_cache = &self.appstream_caches[0];
            let name = crate::fl!("flatpak-runtimes");
            let summary = crate::fl!("system-packages-summary", count = system_packages.len());
            let mut description = String::new();
            let mut flatpak_refs = Vec::with_capacity(system_packages.len());
            let mut extra = HashMap::new();
            for (flatpak_ref, version) in system_packages {
                let _ = writeln!(description, " * {}: {}", flatpak_ref, version);
                // Store version info for the release notes display
                extra.insert(format!("{}_installed", flatpak_ref), version);
                flatpak_refs.push(flatpak_ref);
            }
            //TODO: translate
            packages.push(Package {
                id: AppId::system(),
                icon: widget::icon::from_name("package-x-generic")
                    .size(128)
                    .handle(),
                //TODO: fill in more AppInfo fields
                info: Arc::new(AppInfo {
                    source_id: appstream_cache.source_id.clone(),
                    source_name: appstream_cache.source_name.clone(),
                    name,
                    summary,
                    description,
                    flatpak_refs,
                    ..Default::default()
                }),
                version: String::new(),
                extra,
            });
        }

        packages
    }
}

impl Backend for Flatpak {
    fn load_caches(&mut self, refresh: Refresh) -> Result<(), Box<dyn Error>> {
        let inst = self.installation()?;
        let mut appstream_caches = std::mem::take(&mut self.appstream_caches);
        let user = self.user;
        let pool = Arc::new(match refresh {
            Refresh::Background => background_pool(),
            _ => None,
        });
        let local_set = tokio::task::LocalSet::new();

        self.appstream_caches = futures::executor::block_on(async move {
            local_set.run_until(async move {
                if refresh != Refresh::No {
                    if let Ok(remotes) = inst.list_remotes(Cancellable::NONE) {
                        remotes.into_iter()
                            .filter_map(|remote| remote.name())
                            .for_each(|remote_name| {
                                log::info!("updating flatpak remote {remote_name}");
                                if let Err(why) =
                                    inst.update_remote_sync(&remote_name, Cancellable::NONE)
                                {
                                    log::error!(
                                        "failed to update flatpak remote {remote_name}: {why:?}"
                                    );
                                    return;
                                }

                                log::info!("updating appstream metadata for flatpak remote {remote_name}");
                                if let Err(why) = inst.update_appstream_sync(&remote_name, None, Cancellable::NONE) {
                                    log::error!(
                                        "failed to update flatpak remote {remote_name} appstream metadata: {why:?}"
                                    );
                                    return;
                                }
                            });
                    }

                    // New metadata lies in another directory, so look for the files again. Otherwise the cache of the
                    // old ones still seems to be right.
                    if let Some(locale) = appstream_caches.first().map(|x| x.locale.clone()) {
                        match Self::new(user, &locale) {
                            Ok(new) => appstream_caches = new.appstream_caches,
                            Err(err) => {
                                log::warn!("failed to look for new metadata: {}", err);
                            }
                        }
                    }
                }

                // Parallel reload of appstream caches.
                appstream_caches
                    .into_iter()
                    .map(|mut cache| {
                        let pool = pool.clone();
                        async move {
                            tokio::task::spawn_blocking(move || {
                                match pool.as_ref() {
                                    Some(pool) => pool.install(|| cache.reload()),
                                    None => cache.reload(),
                                }
                                cache
                            })
                            .await
                            .expect("flatpak worker thread failed to join")
                        }
                    })
                    .collect::<futures::stream::FuturesOrdered<_>>()
                    .collect::<Vec<AppstreamCache>>()
                    .await
            })
            .await
        });

        Ok(())
    }

    fn info_caches(&self) -> &[AppstreamCache] {
        &self.appstream_caches
    }

    fn installed(&self) -> Result<Vec<Package>, Box<dyn Error>> {
        let inst = self.installation()?;
        let packages = self.refs_to_packages(inst.list_installed_refs(Cancellable::NONE)?);
        Ok(packages)
    }

    fn updates(&self) -> Result<Vec<Package>, Box<dyn Error>> {
        let inst = self.installation()?;
        let packages =
            self.refs_to_packages(inst.list_installed_refs_for_update(Cancellable::NONE)?);
        Ok(packages)
    }

    fn file_packages(&self, path: &str) -> Result<Vec<Package>, Box<dyn Error>> {
        if !self.user {
            return Err(
                "flatpak backend only supports installing files with user installation"
                    .to_string()
                    .into(),
            );
        }

        if !path.ends_with(".flatpakref") {
            return Err(format!("flatpak backend does not support file {path:?}").into());
        }

        let entry = freedesktop_entry_parser::parse_entry(path)?;
        if !entry.has_section("Flatpak Ref") {
            return Err(format!("flatpak ref {path:?} missing Flatpak Ref section").into());
        }

        let get_attr = |key| entry.get("Flatpak Ref", key).and_then(|attr| attr.first());

        let id = get_attr("Name")
            .ok_or_else(|| format!("flatpak ref {path:?} missing Name attribute"))?;
        let url =
            get_attr("Url").ok_or_else(|| format!("flatpak ref {path:?} missing Url attribute"))?;

        let mut source_id = url.to_string();
        let mut source_name = url.to_string();
        let inst = self.installation()?;
        for remote in inst.list_remotes(Cancellable::NONE)? {
            if remote.url().is_some_and(|u| u == *url) {
                // Check if already installed
                if let Ok(r) = inst.current_installed_app(id, Cancellable::NONE) {
                    return Ok(self.refs_to_packages(vec![r]));
                }
                let Some(name) = remote.name() else {
                    log::warn!("remote {:?} missing name", remote);
                    continue;
                };

                source_id = self.source_id(&name);
                source_name = remote
                    .title()
                    .map(|t| self.source_id(&t))
                    .unwrap_or(source_id.clone());

                break;
            }
        }

        let mut extra = HashMap::new();
        if let Some(branch) = get_attr("Branch") {
            extra.insert("branch".to_string(), branch.to_string());
        }

        Ok(vec![Package {
            id: AppId::new(id),
            icon: widget::icon::from_name("package-x-generic")
                .size(128)
                .handle(),
            //TODO: fill in more AppInfo fields
            info: Arc::new(AppInfo {
                source_id,
                source_name,
                name: get_attr("Title").unwrap_or(id).to_string(),
                summary: get_attr("Comment").cloned().unwrap_or_default(),
                description: get_attr("Description").cloned().unwrap_or_default(),
                urls: get_attr("Homepage")
                    .map(|h| vec![AppUrl::Homepage(h.to_string())])
                    .unwrap_or_default(),
                package_paths: vec![path.to_string()],
                ..Default::default()
            }),
            version: String::new(),
            extra,
        }])
    }

    fn operation(
        &self,
        op: &Operation,
        cancel: &Cancel,
        callback: Box<dyn FnMut(f32) + 'static>,
    ) -> Result<(), Box<dyn Error>> {
        let callback = Rc::new(RefCell::new(callback));
        let inst = self.installation()?;
        let total_ops = Rc::new(Cell::new(0));
        let cancellable = Cancellable::new();
        let tx = Transaction::for_installation(&inst, Some(&cancellable))?;
        {
            let total_ops = total_ops.clone();
            tx.connect_ready(move |tx| {
                total_ops.set(tx.operations().len());
                true
            });
        }
        let started_ops = Rc::new(Cell::new(0));
        let cancel = cancel.clone();
        let cancel_tx = cancellable.clone();
        tx.connect_new_operation(move |_, op, progress| {
            let current_op = started_ops.get();
            started_ops.set(current_op + 1);
            let progress_per_op = 100.0 / (total_ops.get().max(started_ops.get()) as f32);
            log::info!(
                "Operation {}: {:?} {:?}",
                current_op,
                op.operation_type(),
                op.get_ref()
            );
            let callback = callback.clone();
            let cancel = cancel.clone();
            let cancel_tx = cancel_tx.clone();
            // The default is one report a second
            progress.set_update_frequency(250);
            progress.connect_changed(move |progress| {
                if cancel.load(Ordering::Relaxed) {
                    cancel_tx.cancel();
                    return;
                }
                log::debug!(
                    "{}: {}%",
                    progress.status().unwrap_or_default(),
                    progress.progress()
                );
                let op_progress = (progress.progress() as f32) / 100.0;
                let total_progress = ((current_op as f32) + op_progress) * progress_per_op;
                let mut callback = callback.borrow_mut();
                callback(total_progress)
            });
        });
        if self.fill(&inst, &tx, op)? {
            tx.run(Some(&cancellable))?;
        }
        self.finish(&inst, op)
    }

    fn plan(&self, op: &Operation) -> Result<Option<Vec<Step>>, Box<dyn Error>> {
        let inst = self.installation()?;
        let tx = Transaction::for_installation(&inst, Cancellable::NONE)?;
        let steps = Rc::new(RefCell::new(None));
        {
            let steps = steps.clone();
            let inst = inst.clone();
            tx.connect_ready(move |tx| {
                let list = tx
                    .operations()
                    .into_iter()
                    .filter_map(|op| {
                        let ref_ = op.get_ref()?.to_string();
                        let replaces = Ref::parse(&ref_)
                            .ok()
                            .and_then(|r| installed_ref(&inst, &r))
                            .map_or(0, |r| r.installed_size());
                        Some(Step {
                            ref_,
                            download: op.download_size(),
                            installed: op.installed_size(),
                            replaces,
                        })
                    })
                    .collect::<Vec<_>>();
                *steps.borrow_mut() = Some(list);
                // This was only a question: stop before anything is changed
                false
            });
        }
        if !self.fill(&inst, &tx, op)? {
            return Ok(None);
        }
        let result = tx.run(Cancellable::NONE);
        match steps.take() {
            // `run` reports that it was aborted, as it should
            Some(steps) => Ok(Some(steps)),
            None => {
                result?;
                Ok(Some(Vec::new()))
            }
        }
    }

    fn usage(&self) -> Result<Option<Usage>, Box<dyn Error>> {
        let inst = self.installation()?;
        let unused = inst
            .list_unused_refs(None, Cancellable::NONE)?
            .iter()
            .filter_map(|r| r.format_ref())
            .collect::<Vec<_>>();
        let mut usage = Usage::default();
        for r in inst.list_installed_refs(Cancellable::NONE)? {
            let (Some(name), Some(ref_)) = (r.name(), r.format_ref()) else {
                continue;
            };
            if r.kind() == RefKind::App {
                *usage.apps.entry(name.to_string()).or_default() += r.installed_size();
            } else {
                let is_unused = unused.contains(&ref_);
                // Flatpak reports the size of all languages, but only has some of them
                let size = match r.deploy_dir() {
                    Some(dir) if name.ends_with(".Locale") => {
                        crate::storage::directory_size(std::path::Path::new(dir.as_str()))
                    }
                    _ => r.installed_size(),
                };
                usage.runtimes.push((ref_.to_string(), size, is_unused));
            }
        }
        usage.runtimes.sort_by_key(|x| std::cmp::Reverse(x.1));
        Ok(Some(usage))
    }

    fn is_older_than(&self, age: Duration) -> bool {
        let Ok(remotes) = self
            .installation()
            .and_then(|inst| inst.list_remotes(Cancellable::NONE))
        else {
            return false;
        };
        remotes.iter().filter(|x| !x.is_disabled()).any(|remote| {
            remote
                .appstream_timestamp(None)
                .and_then(|x| x.path())
                .and_then(|x| fs::metadata(x).ok())
                .and_then(|x| x.modified().ok())
                .and_then(|x| x.elapsed().ok())
                .is_some_and(|x| x > age)
        })
    }
}

fn installed_ref(inst: &Installation, r: &Ref) -> Option<libflatpak::InstalledRef> {
    inst.installed_ref(
        r.kind(),
        &r.name().unwrap_or_default(),
        r.arch().as_deref(),
        r.branch().as_deref(),
        Cancellable::NONE,
    )
    .ok()
}

impl Flatpak {
    /// Add what `op` asks for to `tx`. Returns `false` if there is nothing to run.
    fn fill(
        &self,
        inst: &Installation,
        tx: &Transaction,
        op: &Operation,
    ) -> Result<bool, Box<dyn Error>> {
        match &op.kind {
            OperationKind::Install => {
                for info in op.infos.iter() {
                    if !info.package_paths.is_empty() {
                        for package_path in info.package_paths.iter() {
                            log::info!("installing flatpak ref {:?}", package_path);
                            //TODO: keep package data in memory?
                            let data = fs::read(package_path)?;
                            let bytes = glib::Bytes::from_owned(data);
                            tx.add_install_flatpakref(&bytes)?;
                        }
                    } else {
                        for r_str in info.flatpak_refs.iter() {
                            let r = match Ref::parse(r_str) {
                                Ok(ok) => ok,
                                Err(err) => {
                                    log::warn!("failed to parse flatpak ref {:?}: {}", r_str, err);
                                    continue;
                                }
                            };
                            for remote in inst.list_remotes(Cancellable::NONE)? {
                                let Some(remote_name) = remote.name() else {
                                    continue;
                                };
                                if self.source_id(&remote_name) != info.source_id {
                                    continue;
                                }
                                match inst.fetch_remote_ref_sync(
                                    &remote_name,
                                    r.kind(),
                                    &r.name().unwrap_or_default(),
                                    r.arch().as_deref(),
                                    r.branch().as_deref(),
                                    Cancellable::NONE,
                                ) {
                                    Ok(_) => {}
                                    Err(err) => {
                                        log::info!(
                                            "failed to find {} in {}: {}",
                                            r_str,
                                            remote_name,
                                            err
                                        );
                                        continue;
                                    }
                                };

                                log::info!(
                                    "installing flatpak {} from remote {}",
                                    r_str,
                                    remote_name
                                );
                                tx.add_install(&remote_name, r_str, &[])?;
                                //TODO: install all refs?
                                break;
                            }
                        }
                    }
                }
            }
            OperationKind::Uninstall { purge_data } => {
                for info in op.infos.iter() {
                    for r_str in info.flatpak_refs.iter() {
                        let r = match Ref::parse(r_str) {
                            Ok(ok) => ok,
                            Err(err) => {
                                log::warn!("failed to parse flatpak ref {}: {}", r_str, err);
                                continue;
                            }
                        };
                        if installed_ref(inst, &r).is_none() {
                            log::info!("failed to find {} installed locally", r_str);
                            continue;
                        }
                        log::info!(
                            "uninstalling flatpak {} (purge_data: {})",
                            r_str,
                            purge_data
                        );
                        tx.add_uninstall(r_str)?;
                    }
                }
            }
            OperationKind::RemoveUnused => {
                let unused = inst.list_unused_refs(None, Cancellable::NONE)?;
                for r_str in unused.iter().filter_map(|r| r.format_ref()) {
                    log::info!("removing unused {}", r_str);
                    tx.add_uninstall(&r_str)?;
                }
                return Ok(!unused.is_empty());
            }
            OperationKind::Update => {
                //TODO: deduplicate code
                for info in op.infos.iter() {
                    for r_str in info.flatpak_refs.iter() {
                        let r = match Ref::parse(r_str) {
                            Ok(ok) => ok,
                            Err(err) => {
                                log::warn!("failed to parse flatpak ref {}: {}", r_str, err);
                                continue;
                            }
                        };
                        let id = r.name().unwrap_or_default();
                        match inst.installed_ref(
                            r.kind(),
                            &id,
                            r.arch().as_deref(),
                            r.branch().as_deref(),
                            Cancellable::NONE,
                        ) {
                            Ok(inst_r) => {
                                if let Some(eol_rebase) = inst_r.eol_rebase() {
                                    log::info!("eol rebase: {} -> {}", r_str, eol_rebase);
                                    let origin = inst_r.origin().unwrap_or_default();
                                    unsafe {
                                        // Subpaths is NULL for installing complete ref
                                        let subpaths = ptr::null_mut();
                                        let mut previous_ids = [id.as_ptr(), ptr::null()];
                                        let mut error: *mut libflatpak::glib::ffi::GError =
                                            ptr::null_mut();
                                        //TODO: wrap in libflatpak crate
                                        if libflatpak::ffi::flatpak_transaction_add_rebase(
                                            tx.as_ptr(),
                                            origin.as_ptr(),
                                            eol_rebase.as_ptr(),
                                            subpaths,
                                            previous_ids.as_mut_ptr(),
                                            &mut error,
                                        ) == 0
                                        {
                                            let error_message = if error.is_null() {
                                                "unspecified error".to_string()
                                            } else {
                                                libflatpak::glib::Error::from_glib_ptr_borrow(
                                                    &error,
                                                )
                                                .message()
                                                .to_string()
                                            };
                                            //TODO: get message from error
                                            return Err(format!(
                                                "failed to rebase {} to {}: {}",
                                                r_str, eol_rebase, error_message
                                            )
                                            .into());
                                        }
                                    }

                                    log::info!("uninstalling {} after rebase", r_str);
                                    tx.add_uninstall(r_str)?;
                                } else {
                                    log::info!("updating flatpak {}", r_str);
                                    tx.add_update(r_str, &[], None)?;
                                }
                            }
                            Err(err) => {
                                log::info!("failed to find {} installed locally: {}", r_str, err);
                            }
                        }
                    }
                }
            }
            OperationKind::RepositoryAdd(_) => return Ok(false),
            OperationKind::RepositoryRemove(rms, force) => {
                let mut installed = Vec::new();
                for r in inst.list_installed_refs(Cancellable::NONE)? {
                    let Some(origin) = r.origin() else {
                        continue;
                    };
                    if !rms.iter().any(|rm| rm.id == origin) {
                        continue;
                    }
                    if *force {
                        let Some(ref_str) = r.format_ref() else {
                            continue;
                        };
                        tx.add_uninstall(ref_str.as_str())?;
                    } else {
                        let Some(name) = r.name() else { continue };
                        let appdata_name = r.appdata_name().unwrap_or_else(|| name.clone());
                        installed.push((name.to_string(), appdata_name.to_string()));
                    }
                }
                if !installed.is_empty() {
                    installed.sort_by(|a, b| crate::LANGUAGE_SORTER.compare(&a.1, &b.1));
                    return Err(RepositoryRemoveError {
                        rms: rms.clone(),
                        installed,
                    }
                    .into());
                }
                return Ok(*force);
            }
        }
        Ok(true)
    }

    /// What is left to do once the transaction is through
    fn finish(&self, inst: &Installation, op: &Operation) -> Result<(), Box<dyn Error>> {
        match &op.kind {
            OperationKind::Uninstall { purge_data: true } => {
                // User data is always stored in ~/.var/app/<app-id> regardless of installation type
                let Some(home) = std::env::var_os("HOME") else {
                    return Ok(());
                };
                let data = std::path::Path::new(&home).join(".var/app");
                for r_str in op.infos.iter().flat_map(|info| info.flatpak_refs.iter()) {
                    let Some(id) = Ref::parse(r_str).ok().and_then(|r| r.name()) else {
                        continue;
                    };
                    let path = data.join(id.as_str());
                    if path.is_dir() {
                        log::info!("removing user data {:?}", path);
                        if let Err(err) = fs::remove_dir_all(&path) {
                            log::warn!("failed to remove user data {:?}: {}", path, err);
                        }
                    }
                }
            }
            OperationKind::RepositoryAdd(adds) => {
                let mut remotes = Vec::with_capacity(adds.len());
                for add in adds.iter() {
                    remotes.push(Remote::from_file(&add.id, &glib::Bytes::from(&add.data))?);
                }
                for remote in remotes {
                    inst.add_remote(&remote, true, Cancellable::NONE)?;
                }
            }
            OperationKind::RepositoryRemove(rms, _) => {
                for rm in rms.iter() {
                    inst.remove_remote(&rm.id, Cancellable::NONE)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
