//! Chat image thumbnail/original LRU caches, full-screen viewer state,
//! and photo picker / clipboard upload actions.

use super::*;
use crate::images::{
    MAX_CHAT_IMAGE_FULL_BYTES, MAX_CHAT_IMAGE_THUMB_EDGE, MAX_PENDING_UPLOADS,
    MAX_UPLOAD_IMAGE_BYTES, build_data_uri, encode_base64_standard, ext_for_mime, image_filename,
};
use nsh_core::geometry::DevicePixels;
use nsh_core::picker::PickRequest;

const MAX_THUMB_CACHE: usize = 64;
const MAX_FULL_CACHE: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageThumbState {
    Loading,
    Ready {
        uri: String,
        width: u32,
        height: u32,
        orig_width: u32,
        orig_height: u32,
        orig_size: u64,
    },
    Unsupported,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageFullState {
    Loading,
    Ready { uri: String, size: u64 },
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageViewerTarget {
    pub host_id: String,
    pub path: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingChatImage {
    pub id: String,
    pub filename: String,
    pub mime: String,
    pub preview_uri: String,
    pub content_base64: String,
    pub size: u64,
}

pub fn image_cache_key(host_id: &str, path: &str) -> String {
    format!("{host_id}\u{1f}{path}")
}

fn touch_lru(order: &mut std::collections::VecDeque<String>, key: &str, cap: usize) -> Vec<String> {
    if let Some(pos) = order.iter().position(|k| k == key) {
        order.remove(pos);
    }
    order.push_back(key.to_owned());
    let mut evicted = Vec::new();
    while order.len() > cap {
        if let Some(old) = order.pop_front() {
            evicted.push(old);
        }
    }
    evicted
}

impl AppState {
    /// Request a resized thumbnail for `(host_id, path)` if not already cached
    /// or in flight. Older `yard-agent` binaries without `image_thumbnail`
    /// transition cleanly to `ImageThumbState::Unsupported` without fetching
    /// the full multi-MB original.
    pub fn ensure_image_thumbnail(&self, host_id: &str, path: &str) {
        if host_id.is_empty() || path.is_empty() || !self.runtime_available {
            return;
        }
        let key = image_cache_key(host_id, path);
        let already = self
            .chat_image_thumbs
            .with_untracked(|map| map.contains_key(&key));
        if already {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        let evicted = touch_lru(&mut self.image_thumb_order.borrow_mut(), &key, MAX_THUMB_CACHE);
        self.chat_image_thumbs.update(|map| {
            for old in evicted {
                map.remove(&old);
            }
            map.insert(key.clone(), ImageThumbState::Loading);
        });
        let cached_caps = self.host_image_caps.borrow().get(host_id).copied();
        let host = host_id.to_owned();
        let host_work = host.clone();
        let p = path.to_owned();
        let key_apply = key.clone();
        self.run_background(
            move || -> Result<(Option<(bool, bool)>, Option<yard_core::ImageThumbnailMeta>), String> {
                let caps = match cached_caps {
                    Some(c) => c,
                    None => core.image_capabilities(Some(&host_work))?,
                };
                if !caps.0 {
                    return Ok((Some(caps), None));
                }
                let thumb = core.read_image_thumbnail(Some(&host_work), &p, MAX_CHAT_IMAGE_THUMB_EDGE)?;
                Ok((Some(caps), Some(thumb)))
            },
            move |st, res| match res {
                Ok((Some(caps), Some(thumb))) => {
                    st.host_image_caps.borrow_mut().insert(host.clone(), caps);
                    let uri = build_data_uri(&thumb.mime, &thumb.content_base64);
                    st.chat_image_thumbs.update(|map| {
                        map.insert(
                            key_apply,
                            ImageThumbState::Ready {
                                uri,
                                width: thumb.width,
                                height: thumb.height,
                                orig_width: thumb.orig_width,
                                orig_height: thumb.orig_height,
                                orig_size: thumb.orig_size,
                            },
                        );
                    });
                }
                Ok((Some(caps), None)) => {
                    st.host_image_caps.borrow_mut().insert(host.clone(), caps);
                    st.chat_image_thumbs.update(|map| {
                        map.insert(key_apply, ImageThumbState::Unsupported);
                    });
                }
                Ok((None, None)) => {
                    st.chat_image_thumbs.update(|map| {
                        map.insert(key_apply, ImageThumbState::Unsupported);
                    });
                }
                Ok((None, Some(thumb))) => {
                    let uri = build_data_uri(&thumb.mime, &thumb.content_base64);
                    st.chat_image_thumbs.update(|map| {
                        map.insert(
                            key_apply,
                            ImageThumbState::Ready {
                                uri,
                                width: thumb.width,
                                height: thumb.height,
                                orig_width: thumb.orig_width,
                                orig_height: thumb.orig_height,
                                orig_size: thumb.orig_size,
                            },
                        );
                    });
                }
                Err(err) => {
                    st.chat_image_thumbs.update(|map| {
                        map.insert(key_apply, ImageThumbState::Failed(err));
                    });
                }
            },
        );
    }

    /// Explicitly fetch the full-resolution original image bytes on user tap.
    pub fn load_full_image(&self, host_id: &str, path: &str) {
        if host_id.is_empty() || path.is_empty() || !self.runtime_available {
            return;
        }
        let key = image_cache_key(host_id, path);
        let cur = self.chat_image_fulls.with_untracked(|map| map.get(&key).cloned());
        if matches!(cur, Some(ImageFullState::Loading | ImageFullState::Ready { .. })) {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        let evicted = touch_lru(&mut self.image_full_order.borrow_mut(), &key, MAX_FULL_CACHE);
        self.chat_image_fulls.update(|map| {
            for old in evicted {
                map.remove(&old);
            }
            map.insert(key.clone(), ImageFullState::Loading);
        });
        let host = host_id.to_owned();
        let p = path.to_owned();
        let p_work = p.clone();
        let key_apply = key;
        self.run_background(
            move || core.read_file_bytes(Some(&host), &p_work, MAX_CHAT_IMAGE_FULL_BYTES),
            move |st, res| match res {
                Ok(meta) if meta.truncated => {
                    st.chat_image_fulls.update(|map| {
                        map.insert(
                            key_apply,
                            ImageFullState::Failed(st.t_untracked("image.tooLarge").to_owned()),
                        );
                    });
                }
                Ok(meta) => {
                    let mime = match p
                        .rsplit_once('.')
                        .map(|(_, e)| e.to_ascii_lowercase())
                        .as_deref()
                    {
                        Some("jpg" | "jpeg") => "image/jpeg",
                        Some("webp") => "image/webp",
                        Some("gif") => "image/gif",
                        Some("svg") => "image/svg+xml",
                        _ => "image/png",
                    };
                    let uri = build_data_uri(mime, &meta.content_base64);
                    st.chat_image_fulls.update(|map| {
                        map.insert(
                            key_apply,
                            ImageFullState::Ready {
                                uri,
                                size: meta.size,
                            },
                        );
                    });
                }
                Err(err) => {
                    st.chat_image_fulls.update(|map| {
                        map.insert(key_apply, ImageFullState::Failed(err));
                    });
                }
            },
        );
    }

    pub fn open_image_viewer(&self, host_id: &str, path: &str) {
        self.image_viewer_target.set(Some(ImageViewerTarget {
            host_id: host_id.to_owned(),
            path: path.to_owned(),
            title: image_filename(path),
        }));
        self.image_viewer_open.set(true);
        self.ensure_image_thumbnail(host_id, path);
    }

    pub fn close_image_viewer(&self) {
        self.image_viewer_open.set(false);
    }

    pub fn remove_pending_chat_image(&self, id: &str) {
        self.pending_chat_images
            .update(|list| list.retain(|img| img.id != id));
    }

    pub fn clear_pending_chat_images(&self) {
        self.pending_chat_images.set(Vec::new());
    }

    fn push_pending_image(&self, filename: String, mime: String, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        if bytes.len() > MAX_UPLOAD_IMAGE_BYTES {
            self.show_toast(self.t_untracked("image.tooLarge"));
            return;
        }
        let existing = self.pending_chat_images.with_untracked(Vec::len);
        if existing >= MAX_PENDING_UPLOADS {
            self.show_toast(self.t_untracked("image.maxPending"));
            return;
        }
        let b64 = encode_base64_standard(&bytes);
        let preview_uri = build_data_uri(&mime, &b64);
        let id = format!("img-{}", self.next_seq());
        let size = bytes.len() as u64;
        self.pending_chat_images.update(|list| {
            list.push(PendingChatImage {
                id,
                filename,
                mime,
                preview_uri,
                content_base64: b64,
                size,
            });
        });
    }

    /// Open the native photo picker (Android Photo Picker / system gallery).
    pub fn pick_chat_images(&self) {
        if !self.runtime_available {
            return;
        }
        let existing = self.pending_chat_images.with_untracked(Vec::len);
        if existing >= MAX_PENDING_UPLOADS {
            self.show_toast(self.t_untracked("image.maxPending"));
            return;
        }
        let remain = (MAX_PENDING_UPLOADS - existing) as u32;
        let st = self.clone();
        self.spawn_app(async move {
            let mut req = PickRequest::new(remain > 1, remain);
            req.max_dimension = Some(DevicePixels(1600));
            let files = nsh_core::element::pick_images(req).await;
            for file in files {
                let bytes = file.data.bytes().to_vec();
                let mime = if file.mime.trim().is_empty() {
                    "image/jpeg".to_owned()
                } else {
                    file.mime
                };
                let name = if file.name.trim().is_empty() {
                    format!("photo.{}", ext_for_mime(&mime))
                } else {
                    file.name
                };
                st.push_pending_image(name, mime, bytes);
            }
        });
    }

    /// Read an image from the system clipboard (Android JNI `ClipboardManager`).
    pub fn paste_chat_image(&self) {
        if !self.runtime_available {
            return;
        }
        let existing = self.pending_chat_images.with_untracked(Vec::len);
        if existing >= MAX_PENDING_UPLOADS {
            self.show_toast(self.t_untracked("image.maxPending"));
            return;
        }
        self.run_background(
            crate::images::read_android_clipboard_image,
            |st, res| match res {
                Ok(Some((filename, mime, bytes))) => st.push_pending_image(filename, mime, bytes),
                Ok(None) => st.show_toast(st.t_untracked("image.clipboardEmpty")),
                Err(err) => st.show_toast(st.tf_untracked("image.pasteFailed", &[("err", &err)])),
            },
        );
    }
}
