//! Artwork is local to Janus. Decoding never runs on the render thread.
use super::*;
use crate::theme::backdrop;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    path: PathBuf,
    pub opacity: u8,
}
type Asset = (PathBuf, Arc<RenderImage>);
#[derive(Default)]
pub(super) struct Cache {
    applied: Option<Asset>,
    pub(super) picked: Option<Asset>,
    generation: u64,
    pub pending: bool,
    failed: bool,
}
impl Cache {
    pub fn cancel(&mut self) {
        self.generation += 1;
        self.pending = false;
        self.failed = false;
        self.picked = None;
    }
    fn finish(&mut self, id: u64) -> bool {
        if self.generation != id || !self.pending {
            return false;
        }
        self.pending = false;
        true
    }
    pub fn commit(&mut self, values: &Values) {
        self.applied = values.artwork.as_ref().and_then(|s| {
            self.picked
                .take()
                .or_else(|| self.applied.take())
                .filter(|a| a.0 == s.path)
        });
        self.cancel();
    }
}
impl Preferences {
    pub(crate) fn restore_artwork(&self, cx: &mut Context<JanusApp>) {
        let Some(selection) = self.applied().artwork.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let path = selection.path.clone();
            let asset = cx
                .background_spawn(async move { backdrop::load(&path).map(|image| (path, image)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let p = &mut app.preferences;
                if p.artwork.applied.is_none()
                    && p.applied()
                        .artwork
                        .as_ref()
                        .is_some_and(|s| s.path == selection.path)
                {
                    p.artwork.applied = asset.ok();
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn image_for(&self, v: &Values) -> Option<Arc<RenderImage>> {
        let selection = v.artwork.as_ref()?;
        let draft = std::ptr::eq(v, &self.state.draft);
        self.artwork
            .picked
            .iter()
            .filter(|_| draft)
            .chain(&self.artwork.applied)
            .find(|a| a.0 == selection.path)
            .map(|a| a.1.clone())
    }
    pub(crate) fn has_artwork(&self, route: Route) -> bool {
        let v = self.appearance_for(route);
        !v.contrast && self.image_for(v).is_some()
    }
    pub(crate) fn workspace_body(
        &self,
        route: Route,
        record_picker: bool,
        t: Tokens,
        content: AnyElement,
    ) -> Div {
        let body = div().flex_1().min_h_0().overflow_hidden();
        let v = self.appearance_for(route);
        let Some(image) = self.image_for(v).filter(|_| !v.contrast) else {
            return body.child(content);
        };
        let opacity = backdrop::opacity(v.artwork.as_ref().unwrap().opacity);
        let layer = img(image)
            .rounded(px(crate::state::navigation::FRAME_RADIUS))
            .object_fit(ObjectFit::Cover)
            .absolute()
            .inset_0()
            .size_full()
            .opacity(opacity);
        let body = body.relative().child(layer);
        // Home cards have opaque surfaces. Elsewhere protect the entire reading area.
        if route == Route::Home && !record_picker {
            body.child(content)
        } else {
            body.py(px(space::XS))
                .child(div().size_full().bg(rgb(t.status_surface())).child(content))
        }
    }
}
fn choose(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    let cache = &mut app.preferences.artwork;
    if cache.pending {
        return;
    }
    cache.pending = true;
    cache.failed = false;
    cache.generation += 1;
    let id = cache.generation;
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.notify();
    cx.spawn(async move |this, cx| {
        let result = match picker.await {
            Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                let path = paths.remove(0);
                cx.background_spawn(async move {
                    backdrop::load(&path)
                        .map(|image| Some((path, image)))
                        .map_err(|_| ())
                })
                .await
            }
            Ok(Ok(None)) => Ok(None),
            _ => Err(()),
        };
        let _ = this.update(cx, |app, cx| {
            let p = &mut app.preferences;
            if !p.artwork.finish(id) {
                return;
            }
            match result {
                Ok(Some(asset)) => {
                    let a = &mut p.state.draft.artwork;
                    let opacity = a.as_ref().map_or(backdrop::DEFAULT_OPACITY, |s| s.opacity);
                    *a = Some(Selection {
                        path: asset.0.clone(),
                        opacity,
                    });
                    p.artwork.picked = Some(asset);
                    p.state.note = None;
                }
                Ok(None) => (),
                Err(()) => p.artwork.failed = true,
            }
            cx.notify();
        });
    })
    .detach();
}
#[inline(never)]
pub(super) fn panel(p: &Preferences, en: bool, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = |z, e| visual::word(en, z, e);
    let s = p.state.draft.artwork.as_ref();
    let image = p.image_for(&p.state.draft);
    let mut controls = div()
        .flex()
        .items_center()
        .flex_wrap()
        .justify_end()
        .gap(px(space::SM))
        .child(
            regular_button(Button::new("art-open"))
                .outline()
                .label(w("浏览", "Browse"))
                .disabled(p.artwork.pending)
                .on_click(cx.listener(|app, _, _, cx| choose(app, cx))),
        );
    if s.is_some() || p.artwork.pending {
        controls = controls.child(
            regular_button(Button::new("art-clear"))
                .outline()
                .label(w("清除", "Clear"))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.preferences.artwork.cancel();
                    app.preferences.state.draft.artwork = None;
                    app.preferences.state.note = None;
                    cx.notify();
                })),
        );
    }
    let heading = visual::field(
        &t,
        crate::components::app_icon::IconId::OpenFolder,
        w("工作区背景图片", "Workspace image"),
        "",
        controls,
    )
    .border_b(px(0.));
    if s.is_none() && !p.artwork.pending && !p.artwork.failed {
        return heading;
    }
    let mut body = div()
        .flex()
        .flex_col()
        .min_w_0()
        .flex_1()
        .gap(px(space::SM))
        .pb(px(space::SM));
    if p.artwork.pending {
        body = body.child(
            div()
                .h(px(metrics::ART_HEIGHT))
                .rounded(crate::ui::design::corner::MD)
                .bg(rgb(t.surface)),
        )
    } else if p.artwork.failed || (s.is_some() && image.is_none()) {
        body = body.child(
            note(
                &t,
                w(
                    "图片不可用，请选择本地 PNG、JPEG 或 WebP（≤16 MiB，≤1200 万像素）。",
                    "Choose a local PNG, JPEG or WebP (≤16 MiB, ≤12 MP).",
                ),
            )
            .text_color(rgb(t.warn)),
        );
    }
    if let Some(s) = s {
        let opacity = s.opacity;
        if let Some(image) = image {
            body = body.child(
                div()
                    .flex()
                    .gap(px(space::SM))
                    .items_center()
                    .child(
                        img(image)
                            .object_fit(ObjectFit::Cover)
                            .w(px(metrics::ART_WIDTH))
                            .h(px(metrics::ART_HEIGHT))
                            .opacity(backdrop::opacity(opacity)),
                    )
                    .child(
                        div().min_w_0().truncate().child(
                            s.path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                        ),
                    ),
            );
        }
        let step = |up: bool, cx: &mut Context<JanusApp>| {
            change(
                if up { "art-plus" } else { "art-minus" },
                if up { "+" } else { "−" },
                cx,
                move |v| {
                    if let Some(s) = &mut v.artwork {
                        s.opacity = if up {
                            (s.opacity + 5).min(100)
                        } else {
                            s.opacity.saturating_sub(5).max(5)
                        }
                    }
                },
            )
            .disabled(if up { opacity >= 100 } else { opacity <= 5 })
        };
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(space::SM))
                .child(note(&t, w("图片不透明度", "Image opacity")))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(space::SM))
                        .child(step(false, cx))
                        .child(format!("{opacity}%"))
                        .child(step(true, cx)),
                ),
        );
        if p.state.draft.contrast {
            body = body.child(note(
                &t,
                w("高对比度下隐藏背景图片", "Hidden in high contrast"),
            ))
        }
    }
    // Inset the preview by the same icon and gap used by the field above.
    div().flex().flex_col().flex_none().child(heading).child(
        div()
            .flex()
            .gap(px(space::SM))
            .child(div().w(px(control::INLINE_ICON)).flex_none())
            .child(body),
    )
}

#[cfg(test)]
mod tests {
    use super::{Appearance, Cache, PathBuf, Preferences, Route, Selection};
    #[test]
    fn stale_result_cannot_override_clear() {
        let mut cache = Cache {
            pending: true,
            generation: 1,
            ..Default::default()
        };
        cache.cancel();
        cache.pending = true;
        assert!(!cache.finish(1));
        assert!(cache.finish(2));
        assert!(!cache.finish(2));
    }
    #[test]
    fn preview_isolated_until_commit_and_suppressed_in_high_contrast() {
        let mut p = Preferences::default();
        let path = PathBuf::from("fixture.png");
        let image = super::RenderImage::new(vec![image::Frame::new(image::RgbaImage::new(1, 1))]);
        p.artwork.picked = Some((path.clone(), std::sync::Arc::new(image)));
        p.state.draft.artwork = Some(Selection { path, opacity: 50 });
        assert!(p.has_artwork(Route::Settings));
        assert!(!p.has_artwork(Route::Home));
        p.commit(None).unwrap();
        p.artwork.commit(&p.state.applied);
        assert!(p.has_artwork(Route::Home));
        p.state.draft.contrast = true;
        assert!(!p.has_artwork(Route::Settings));
        assert!(p.has_artwork(Route::Home));
        p.state.draft.artwork = None;
        p.commit(None).unwrap();
        p.artwork.commit(&p.state.applied);
        assert!(!p.has_artwork(Route::Home));
    }
    #[test]
    fn staged_image_is_local_to_appearance() {
        let mut p = Preferences::default();
        let selection = Selection {
            path: PathBuf::from("sample.png"),
            opacity: 20,
        };
        p.state.draft.artwork = Some(selection.clone());
        assert!(p.state.dirty(Appearance));
        assert_eq!(p.appearance_for(Route::Home).artwork, None);
        p.state.discard();
        assert!(p.state.draft.artwork.is_none());
        p.state.draft.artwork = Some(selection.clone());
        p.commit(None).unwrap();
        assert_eq!(p.applied().artwork, Some(selection));
        p.state.draft.artwork.as_mut().unwrap().opacity = 4;
        assert!(p.commit(None).is_err());
        assert_eq!(p.applied().artwork.as_ref().unwrap().opacity, 20);
    }
}
