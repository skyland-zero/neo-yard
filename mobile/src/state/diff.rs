//! Diff staging, discarding, and commit actions.

use super::*;

impl AppState {
    pub fn toggle_stage_file(&self, id: &str) {
        let id = id.to_owned();
        self.changed_files.update(|list| {
            for f in list.iter_mut() {
                if f.id == id {
                    f.staged = !f.staged;
                }
            }
        });
        let staged = self
            .changed_files
            .get_untracked()
            .into_iter()
            .find(|f| f.id == id);
        if let Some(f) = staged {
            if f.staged {
                self.show_toast(format!("已暂存 {}", f.name));
            } else {
                self.show_toast(format!("已取消暂存 {}", f.name));
            }
        }
    }

    pub fn discard_file(&self, id: &str) {
        let Some(f) = self
            .changed_files
            .get_untracked()
            .into_iter()
            .find(|x| x.id == id)
        else {
            return;
        };
        self.changed_files.update(|list| list.retain(|x| x.id != id));
        let next = self.changed_files.get_untracked().first().cloned();
        if let Some(next) = next {
            self.active_diff_file_id.set(next.id);
        }
        self.show_toast(format!("已丢弃 {} 的改动", f.name));
    }

    pub fn commit_staged(&self, message: &str) -> bool {
        let msg = message.trim();
        if msg.is_empty() {
            self.show_toast("请输入提交说明");
            return false;
        }
        let files = self.changed_files.get_untracked();
        let staged_count = files.iter().filter(|f| f.staged).count();
        let count = if staged_count == 0 {
            files.len()
        } else {
            staged_count
        };
        self.changed_files.update(|list| list.retain(|f| !f.staged));
        let next = self.changed_files.get_untracked().first().cloned();
        self.active_diff_file_id
            .set(next.map(|f| f.id).unwrap_or_default());
        self.commit_open.set(false);
        self.show_toast(format!("已提交 {count} 个文件：{msg}"));
        true
    }
}
