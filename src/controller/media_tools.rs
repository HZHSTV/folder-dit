use super::*;

impl Controller {
    pub(crate) fn check_media_tools(
        &mut self,
        selected: Option<PathBuf>,
        refresh: bool,
        repaint: &Repaint,
    ) -> Result<(), String> {
        self.organization_guard()?;
        if self.tools_job.is_some() {
            return Err("正在检查视频工具，请稍候".into());
        }
        if self.export_job.is_some() {
            return Err("请先完成或取消视频导出".into());
        }
        if refresh {
            self.stop_playback();
            self.stop_idle_proxy();
            self.model.autoplay_pending = false;
        }
        self.model.media_tools_checking = true;
        let config = folder::media_tools::default_path();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let sender = self.worker_sender.clone();
        let repaint = repaint.clone();
        let worker = thread::spawn(move || {
            let result = config.and_then(|config| match selected {
                Some(path) => folder::media_tools::configure(&config, &path, &worker_cancel),
                None => folder::media_tools::check(&config, &worker_cancel),
            });
            let _ = sender.send(WorkerResult::MediaTools(refresh, result));
            repaint.request_repaint();
        });
        self.tools_job = Some(VideoExportJob { cancel, worker });
        Ok(())
    }
}
