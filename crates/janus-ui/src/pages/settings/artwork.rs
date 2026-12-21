//! Artwork is local to Janus. Decoding never runs on the render thread.
use super::*;
use crate::theme::backdrop;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    path: PathBuf,
    /// A user-selected preset is also available to conventional materials.
    #[serde(default)]
    explicit: bool,
    pub opacity: u8,
    #[serde(default = "default_blur")]
    pub blur: u8,
    #[serde(default = "default_mix")]
    pub mix: u8,
    #[serde(default = "default_rim")]
    pub rim: u8,
}
pub(super) fn default_selection() -> Option<Selection> {
    Some(Selection {
        path: PathBuf::from(backdrop::BUILTIN_ARTWORK),
        explicit: false,
        opacity: 100,
        blur: default_blur(),
        mix: default_mix(),
        rim: default_rim(),
    })
}
impl Selection {
    fn visible_in(&self, material: usize) -> bool {
        // The legacy default ID was implicit and only appeared with Glass.
        // All other pre-existing paths were explicit user choices.
        material == 4
            || self.explicit
            || self.path != std::path::Path::new(backdrop::BUILTIN_ARTWORK)
    }
}
fn explicit_default_selection() -> Selection {
    let mut selected = default_selection().expect("built-in selection");
    selected.explicit = true;
    selected
}
fn default_blur() -> u8 {
    backdrop::DEFAULT_BLUR
}
fn default_mix() -> u8 {
    backdrop::DEFAULT_MIX
}
fn default_rim() -> u8 {
    backdrop::DEFAULT_RIM
}
type Asset = (PathBuf, backdrop::ArtworkImages);
#[derive(Default)]
pub(super) struct Cache {
    applied: Option<Asset>,
    pub(super) picked: Option<Asset>,
    generation: u64,
    pub pending: bool,
    component_slider:
        std::cell::RefCell<Option<(u8, Entity<gpui_kit::component::slider::SliderState>)>>,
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
                .filter(|a| a.0 == s.path && a.1.sigma == s.blur && a.1.mix == s.mix)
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
            let sigma = selection.blur;
            let mix = selection.mix;
            let asset = cx
                .background_spawn(async move {
                    backdrop::load(&path, sigma, mix).map(|image| (path, image))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let p = &mut app.preferences;
                if p.artwork.applied.is_none()
                    && p.applied().artwork.as_ref().is_some_and(|s| {
                        s.path == selection.path
                            && s.blur == selection.blur
                            && s.mix == selection.mix
                    })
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
            .find(|a| {
                a.0 == selection.path && a.1.sigma == selection.blur && a.1.mix == selection.mix
            })
            .map(|a| a.1.original.clone())
    }
    #[cfg(all(debug_assertions, feature = "fixture-driver"))]
    pub(super) fn seed_glass_fixture(&mut self) {
        if std::env::var("JANUS_BACKEND").as_deref() != Ok("mock")
            || !std::env::args().any(|x| {
                x == "--fixture-driver"
                    || x.strip_prefix("--parity=")
                        .is_some_and(crate::state::parity::supported)
            })
        {
            return;
        }
        let Some(path) = std::env::var_os("JANUS_GLASS_FIXTURE_IMAGE").map(PathBuf::from) else {
            return;
        };
        let Ok(images) = backdrop::load(&path, default_blur(), default_mix()) else {
            return;
        };
        self.state.applied.material = 4;
        self.state.applied.artwork = Some(Selection {
            path: path.clone(),
            explicit: true,
            opacity: 100,
            blur: default_blur(),
            mix: default_mix(),
            rim: default_rim(),
        });
        self.state.applied.theme =
            if std::env::var("JANUS_GLASS_FIXTURE_DARK").as_deref() == Ok("1") {
                2
            } else {
                1
            };
        self.state.draft = self.state.applied.clone();
        self.artwork.applied = Some((path, images));
    }

    /// Native Mock smoke only: load a bundled preset and render a live, enabled
    /// slider without reading or writing the owner's preferences.
    pub(crate) fn smoke_component_transparency_prepare(&mut self) {
        assert!(self.memory_only);
        assert!(self.stage_material(0, false, false));
        let mut selected = default_selection().expect("bundled artwork");
        selected.explicit = true;
        self.artwork.applied = Some((
            selected.path.clone(),
            backdrop::load(&selected.path, selected.blur, selected.mix).expect("bundled artwork"),
        ));
        self.artwork.pending = false;
        self.state.applied.artwork = Some(selected.clone());
        self.state.draft.artwork = Some(selected);
        self.state.applied.component_transparency = 0;
        self.state.draft.component_transparency = 0;
    }

    pub(crate) fn smoke_component_transparency_slider(
        &self,
    ) -> Entity<gpui_kit::component::slider::SliderState> {
        assert!(self.memory_only && self.has_artwork(Route::Settings));
        self.artwork
            .component_slider
            .borrow()
            .as_ref()
            .expect("rendered component slider")
            .1
            .clone()
    }

    pub(crate) fn smoke_component_transparency_verify(&mut self) {
        assert!(self.memory_only);
        assert_eq!(self.state.draft.component_transparency, 65);
        assert_eq!(self.state.applied.component_transparency, 0);
        self.commit(None).expect("apply isolated artwork");
        assert_eq!(self.state.applied.component_transparency, 65);
        assert!(self.glass_style(Route::Home, Tokens::LIGHT).translucent());
    }

    pub(crate) fn glass_active(&self, route: Route) -> bool {
        let v = self.appearance_for(route);
        v.material == 4 && self.has_artwork(route)
    }

    pub(crate) fn glass_style(&self, route: Route, t: Tokens) -> crate::theme::glass::Glass {
        if let Some(scoped) = crate::theme::glass::current() {
            return scoped;
        }
        let v = self.appearance_for(route);
        let coat = v.tinted_shell(t);
        let material = self
            .backdrop
            .current(v.material, v.contrast)
            .with_tint(v.tinted_material(), v.opacity);
        let shell = material.shell_tokens(coat);
        self.glass_style_at(
            route,
            shell,
            coat,
            crate::theme::material::glass_stops(&coat, v.opacity),
        )
    }
    /// Child roots are solid; still use precisely the wallpaper's contrast budget.
    pub(crate) fn glass_style_at(
        &self,
        route: Route,
        t: Tokens,
        coat: Tokens,
        root: [u32; 2],
    ) -> crate::theme::glass::Glass {
        let v = self.appearance_for(route);
        let selected = v.artwork.as_ref();
        let enabled = self.glass_active(route);
        let component_transparency = if self.has_artwork(route) {
            v.component_transparency
        } else {
            0
        };
        let draft = std::ptr::eq(v, &self.state.draft);
        let refraction = selected
            .filter(|_| enabled || component_transparency > 0)
            .and_then(|s| {
                self.artwork
                    .picked
                    .iter()
                    .filter(|_| draft)
                    .chain(&self.artwork.applied)
                    .find(|a| a.0 == s.path && a.1.sigma == s.blur && a.1.mix == s.mix)
                    .map(|asset| {
                        let (texture, bounds) = if !enabled {
                            (&asset.1.original, asset.1.original_bounds)
                        } else if crate::ui::luminance(t.ink) > 0.5 {
                            (&asset.1.dark, asset.1.dark_bounds)
                        } else {
                            (&asset.1.light, asset.1.light_bounds)
                        };
                        let root = if enabled {
                            root
                        } else {
                            [t.status_surface(); 2]
                        };
                        let stops = if enabled {
                            crate::theme::material::glass_stops(&coat, v.opacity)
                        } else {
                            root
                        };
                        let opacity = backdrop::glass_opacity(s.opacity, t, stops, bounds);
                        crate::theme::glass::Refraction {
                            texture: texture.clone(),
                            recipe: crate::theme::glass::Recipe::new(root, opacity)
                                .with_texture_upper(bounds[1]),
                            bounds,
                            requested_opacity: backdrop::opacity(s.opacity),
                            cover_viewport: Default::default(),
                            session_projection: false,
                        }
                    })
            });
        crate::theme::glass::Glass {
            enabled,
            component_transparency,
            rim: selected.map_or(default_rim(), |s| s.rim),
            refraction,
        }
    }
    pub(crate) fn has_artwork(&self, route: Route) -> bool {
        let v = self.appearance_for(route);
        !v.contrast
            && v.artwork.as_ref().is_some_and(|s| s.visible_in(v.material))
            && self.image_for(v).is_some()
    }
    pub(crate) fn workspace_body(
        &self,
        route: Route,
        record_picker: bool,
        glass: &crate::theme::glass::Glass,
        t: Tokens,
        content: AnyElement,
    ) -> Div {
        let body = div().flex_1().min_h_0().overflow_hidden();
        let v = self.appearance_for(route);
        if self.glass_active(route) {
            // A single cached image lives behind this window; page surfaces are layered.
            return body.child(content);
        }
        if glass.translucent() {
            // Preserve the ordinary material's opaque frame, and paint a
            // contrast-budgeted image only inside its workspace.
            let device_projection = route
                .is_device()
                .then(|| glass.session_projection_opacity(t, crate::theme::glass::Layer::Workspace))
                .flatten();
            return body
                .relative()
                .children(glass.wallpaper_at(device_projection))
                .child(
                    div()
                        .size_full()
                        .bg(if device_projection.is_some() {
                            gpui_kit::rgba(0)
                        } else {
                            glass.fill(t, crate::theme::glass::Layer::Workspace)
                        })
                        .child(content),
                );
        }
        let Some(image) = self.image_for(v).filter(|_| self.has_artwork(route)) else {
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
pub(super) fn restore_default(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    load_selection(app, explicit_default_selection(), cx);
}
fn preset_selection(old: Option<&Selection>, preset: &backdrop::Preset) -> Selection {
    let mut selection = old.cloned().unwrap_or_else(|| default_selection().unwrap());
    selection.path = PathBuf::from(preset.path);
    selection.explicit = true;
    selection
}
fn select_preset(app: &mut JanusApp, index: usize, cx: &mut Context<JanusApp>) {
    let p = &app.preferences;
    if p.artwork.pending {
        return;
    }
    let selected = preset_selection(p.state.draft.artwork.as_ref(), &backdrop::PRESETS[index]);
    if p.state.draft.artwork.as_ref() != Some(&selected) {
        load_selection(app, selected, cx);
    }
}
fn load_selection(app: &mut JanusApp, selected: Selection, cx: &mut Context<JanusApp>) {
    let p = &mut app.preferences;
    p.artwork.generation += 1;
    p.artwork.failed = false;
    if p.artwork.applied.as_ref().is_some_and(|a| {
        a.0 == selected.path && a.1.sigma == selected.blur && a.1.mix == selected.mix
    }) {
        p.artwork.cancel();
        p.state.draft.artwork = Some(selected);
        p.state.note = None;
        cx.notify();
        return;
    }
    p.artwork.pending = true;
    let generation = p.artwork.generation;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let s = selected.clone();
        let asset = cx
            .background_spawn(
                async move { backdrop::load(&s.path, s.blur, s.mix).map(|a| (s.path, a)) },
            )
            .await;
        let _ = this.update(cx, |app, cx| {
            let p = &mut app.preferences;
            if !p.artwork.finish(generation) {
                return;
            }
            match asset {
                Ok(asset) => {
                    p.state.draft.artwork = Some(selected);
                    p.artwork.picked = Some(asset);
                    p.state.note = None;
                }
                Err(_) => p.artwork.failed = true,
            }
            cx.notify();
        });
    })
    .detach();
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
    let sigma = app
        .preferences
        .state
        .draft
        .artwork
        .as_ref()
        .map_or(default_blur(), |s| s.blur);
    let mix = app
        .preferences
        .state
        .draft
        .artwork
        .as_ref()
        .map_or(default_mix(), |s| s.mix);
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
                    backdrop::load(&path, sigma, mix)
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
                    let opacity = a.as_ref().map_or(
                        if p.state.draft.material == 4 {
                            100
                        } else {
                            backdrop::DEFAULT_OPACITY
                        },
                        |s| s.opacity,
                    );
                    let rim = a.as_ref().map_or(default_rim(), |s| s.rim);
                    *a = Some(Selection {
                        path: asset.0.clone(),
                        explicit: true,
                        opacity,
                        blur: sigma,
                        mix,
                        rim,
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
fn change_filter(app: &mut JanusApp, sigma: u8, mix: u8, cx: &mut Context<JanusApp>) {
    let p = &mut app.preferences;
    let Some(old) = p.state.draft.artwork.clone() else {
        return;
    };
    if p.artwork.pending || (old.blur == sigma && old.mix == mix) {
        return;
    }
    let cached = (old.blur == sigma)
        .then(|| {
            p.artwork
                .picked
                .iter()
                .chain(&p.artwork.applied)
                .find(|a| a.0 == old.path && a.1.sigma == old.blur && a.1.mix == old.mix)
                .map(|a| a.1.clone())
        })
        .flatten();
    p.artwork.pending = true;
    p.artwork.failed = false;
    p.artwork.generation += 1;
    let id = p.artwork.generation;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let path = old.path.clone();
        let result = cx
            .background_spawn(async move {
                match cached {
                    Some(asset) => Ok((path, asset.retone(mix))),
                    None => backdrop::load(&path, sigma, mix).map(|asset| (path, asset)),
                }
            })
            .await;
        let _ =
            this.update(cx, |app, cx| {
                let p = &mut app.preferences;
                if !p.artwork.finish(id) {
                    return;
                }
                match result {
                    Ok(asset) => {
                        if let Some(s) = p.state.draft.artwork.as_mut().filter(|s| {
                            s.path == old.path && s.blur == old.blur && s.mix == old.mix
                        }) {
                            s.blur = sigma;
                            s.mix = mix;
                            p.artwork.picked = Some(asset);
                        }
                    }
                    Err(_) => p.artwork.failed = true,
                }
                cx.notify();
            });
    })
    .detach();
}
fn preset_gallery(p: &Preferences, en: bool, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let selected = p.state.draft.artwork.as_ref();
    let mut gallery = div().flex().flex_wrap().gap(px(space::SM)).w_full();
    // Wrap whole pairs, so the grid is either four columns or two-by-two.
    for first in [0, 2] {
        let mut pair = div().flex().flex_1().min_w(px(210.)).gap(px(space::SM));
        for index in first..first + 2 {
            let preset = &backdrop::PRESETS[index];
            let active = selected.is_some_and(|s| {
                s.visible_in(p.state.draft.material) && s.path == std::path::Path::new(preset.path)
            });
            let title = preset.title(en);
            pair = pair.child(
                div()
                    .id(("art-preset", index))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(space::XXS))
                    .p(px(space::XS))
                    .rounded(crate::ui::design::corner::MD)
                    .border_2()
                    .border_color(rgb(if active { t.accent } else { t.line }))
                    .role(Role::RadioButton)
                    .aria_selected(active)
                    .aria_label(title)
                    .tab_index(0)
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(t.surface_hover)))
                    .focus(move |s| s.border_color(rgb(t.ink)))
                    .child(
                        img(preset.preview())
                            .object_fit(ObjectFit::Cover)
                            .w_full()
                            .h(px(72.))
                            .rounded(crate::ui::design::corner::SM),
                    )
                    .child(
                        div()
                            .text_color(rgb(if active { t.accent } else { t.ink }))
                            .text_center()
                            .truncate()
                            .child(title),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| select_preset(app, index, cx)))
                    .on_key_down(cx.listener(move |app, e: &KeyDownEvent, _, cx| {
                        if !e.is_held
                            && e.keystroke.modifiers == Modifiers::default()
                            && matches!(e.keystroke.key.as_str(), "enter" | "space")
                        {
                            select_preset(app, index, cx);
                            cx.stop_propagation();
                        }
                    })),
            );
        }
        gallery = gallery.child(pair);
    }
    gallery
}
fn component_transparency_row(
    p: &Preferences,
    en: bool,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
    let value = p.state.draft.component_transparency;
    let disabled = p.artwork.pending || !p.has_artwork(Route::Settings);
    let mut slot = p.artwork.component_slider.borrow_mut();
    if !slot.as_ref().is_some_and(|(draft, _)| *draft == value) {
        let state = cx.new(|_| SliderState::new().step(5.).default_value(f32::from(value)));
        cx.subscribe(&state, |app, source, event: &SliderEvent, cx| {
            let current = app
                .preferences
                .artwork
                .component_slider
                .borrow()
                .as_ref()
                .is_some_and(|(_, slider)| slider == &source);
            if current
                && app.preferences.has_artwork(Route::Settings)
                && !app.preferences.artwork.pending
                && let SliderEvent::Change(SliderValue::Single(value)) = event
            {
                let value = value.round().clamp(0., 100.) as u8;
                app.preferences.state.draft.component_transparency = value;
                if let Some((draft, _)) = app
                    .preferences
                    .artwork
                    .component_slider
                    .borrow_mut()
                    .as_mut()
                {
                    *draft = value;
                }
                app.preferences.state.note = None;
                cx.notify();
            }
        })
        .detach();
        *slot = Some((value, state));
    }
    let label = visual::word(en, "组件透明度", "Component transparency");
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(space::SM))
        .child(note(&t, label))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space::SM))
                .child(
                    Slider::new(&slot.as_ref().expect("initialized slider").1)
                        .accessibility_label(label)
                        .disabled(disabled)
                        .w(px(metrics::SELECT_WIDTH)),
                )
                .child(
                    div()
                        .w(px(metrics::NUMERIC_WIDTH))
                        .text_right()
                        .child(format!("{value}%")),
                ),
        )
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
    controls = controls.child(
        regular_button(Button::new("art-default"))
            .outline()
            .label(w("恢复默认图", "Restore default image"))
            .disabled(p.artwork.pending || s == Some(&explicit_default_selection()))
            .on_click(cx.listener(|app, _, _, cx| restore_default(app, cx))),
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
        w("背景图片", "Background image"),
        "",
        controls,
    )
    .border_b(px(0.));
    let mut body = div()
        .flex()
        .flex_col()
        .min_w_0()
        .flex_1()
        .gap(px(space::SM))
        .pb(px(space::SM))
        .child(preset_gallery(p, en, t, cx))
        .child(component_transparency_row(p, en, t, cx));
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
    if let Some(s) = s.filter(|s| s.visible_in(p.state.draft.material)) {
        let opacity = s.opacity;
        if !backdrop::is_builtin(&s.path)
            && let Some(image) = image
        {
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
                .child(note(
                    &t,
                    if p.state.draft.material == 4 {
                        w("第一层背景可见度", "Base background visibility")
                    } else {
                        w("背景图不透明度", "Background image opacity")
                    },
                ))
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
        if p.state.draft.material == 4 {
            let blur = s.blur;
            let mix = s.mix;
            let rim = s.rim;
            let blur_button = |up: bool, cx: &mut Context<JanusApp>| {
                regular_button(Button::new(if up {
                    "art-blur-plus"
                } else {
                    "art-blur-minus"
                }))
                .outline()
                .label(if up { "+" } else { "−" })
                .disabled(p.artwork.pending || if up { blur >= 48 } else { blur <= 4 })
                .on_click(cx.listener(move |app, _, _, cx| {
                    change_filter(
                        app,
                        if up {
                            (blur + 4).min(48)
                        } else {
                            blur.saturating_sub(4).max(4)
                        },
                        mix,
                        cx,
                    )
                }))
            };
            let mix_button = |up: bool, cx: &mut Context<JanusApp>| {
                regular_button(Button::new(if up {
                    "art-mix-plus"
                } else {
                    "art-mix-minus"
                }))
                .outline()
                .label(if up { "+" } else { "−" })
                .disabled(p.artwork.pending || if up { mix >= 100 } else { mix == 0 })
                .on_click(cx.listener(move |app, _, _, cx| {
                    change_filter(
                        app,
                        blur,
                        if up {
                            (mix + 10).min(100)
                        } else {
                            mix.saturating_sub(10)
                        },
                        cx,
                    )
                }))
            };
            let rim_button = |up: bool, cx: &mut Context<JanusApp>| {
                change(
                    if up { "art-rim-plus" } else { "art-rim-minus" },
                    if up { "+" } else { "−" },
                    cx,
                    move |v| {
                        if let Some(s) = v.artwork.as_mut() {
                            s.rim = if up {
                                (s.rim + 10).min(100)
                            } else {
                                s.rim.saturating_sub(10)
                            };
                        }
                    },
                )
                .disabled(if up { rim >= 100 } else { rim == 0 })
            };
            for (label, value, minus, plus) in [
                (
                    w("背景混色比例", "Background tint mix"),
                    format!("{mix}%"),
                    mix_button(false, cx),
                    mix_button(true, cx),
                ),
                (
                    w("模糊程度", "Blur"),
                    format!("{blur} px"),
                    blur_button(false, cx),
                    blur_button(true, cx),
                ),
                (
                    w("边缘高光", "Rim highlight"),
                    format!("{rim}%"),
                    rim_button(false, cx),
                    rim_button(true, cx),
                ),
            ] {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(space::SM))
                        .child(note(&t, label))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(space::SM))
                                .child(minus)
                                .child(value)
                                .child(plus),
                        ),
                );
            }
        }
        if p.state.draft.material == 4 {
            body = body.child(note(&t, w("混色 0% 为原图，100% 为主题黑/白；可见度受文字对比度保护。", "0% mix keeps the original colours, 100% uses theme black/white. Visibility is contrast-protected.")));
        }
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
    use super::{
        Appearance, Cache, PathBuf, Preferences, Route, Selection, default_blur, default_mix,
        default_rim,
    };
    #[test]
    fn built_in_default_migrates_missing_but_preserves_clear_and_custom() {
        use super::Values;
        let default = Values::default();
        assert!(super::backdrop::is_builtin(
            &default.artwork.as_ref().unwrap().path
        ));
        let mut older = serde_json::to_value(&default).unwrap();
        older.as_object_mut().unwrap().remove("artwork");
        let migrated: Values = serde_json::from_value(older).unwrap();
        assert_eq!(migrated.artwork, default.artwork);
        let mut cleared = default.clone();
        cleared.artwork = None;
        let json = serde_json::to_value(&cleared).unwrap();
        assert!(json.get("artwork").unwrap().is_null());
        assert!(
            serde_json::from_value::<Values>(json)
                .unwrap()
                .artwork
                .is_none()
        );
        let mut custom = default;
        custom.artwork.as_mut().unwrap().path = PathBuf::from("custom.png");
        let roundtrip: Values =
            serde_json::from_str(&serde_json::to_string(&custom).unwrap()).unwrap();
        assert_eq!(roundtrip.artwork, custom.artwork);
    }
    #[test]
    fn preset_switch_preserves_parameters_and_roundtrips_each_path() {
        let mut v = super::Values::default();
        let mut old = super::default_selection().unwrap();
        old.opacity = 70;
        old.mix = 20;
        old.blur = 16;
        old.rim = 90;
        for preset in &super::backdrop::PRESETS {
            let selected = super::preset_selection(Some(&old), preset);
            assert_eq!(selected.path, PathBuf::from(preset.path));
            assert_eq!(
                (selected.opacity, selected.mix, selected.blur, selected.rim),
                (70, 20, 16, 90)
            );
            v.artwork = Some(selected.clone());
            let restored: super::Values =
                serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
            assert_eq!(restored.artwork, Some(selected));
        }
        let selected = super::preset_selection(None, &super::backdrop::PRESETS[0]);
        assert_eq!(selected, super::explicit_default_selection());
    }
    #[test]
    fn explicit_presets_work_in_every_material_and_legacy_default_stays_implicit() {
        let implicit = super::default_selection().unwrap();
        let mut legacy = serde_json::to_value(&implicit).unwrap();
        legacy.as_object_mut().unwrap().remove("explicit");
        let restored: Selection = serde_json::from_value(legacy.clone()).unwrap();
        for material in 0..crate::theme::material::PICKER.len() {
            assert_eq!(restored.visible_in(material), material == 4);
        }
        // Legacy non-default built-ins could only have been selected by the user.
        legacy["path"] = serde_json::json!(super::backdrop::PRESETS[1].path);
        let selected_legacy: Selection = serde_json::from_value(legacy).unwrap();
        assert!(selected_legacy.visible_in(0));
        for preset in &super::backdrop::PRESETS {
            let chosen = super::preset_selection(Some(&implicit), preset);
            let chosen: Selection =
                serde_json::from_str(&serde_json::to_string(&chosen).unwrap()).unwrap();
            assert!(chosen.explicit);
            for material in 0..crate::theme::material::PICKER.len() {
                assert!(chosen.visible_in(material));
            }
        }
        assert!(super::explicit_default_selection().visible_in(0));
    }
    #[test]
    fn implicit_glass_default_and_explicit_artwork_render_in_correct_materials() {
        let mut p = Preferences::default();
        let selection = super::default_selection().unwrap();
        let image = std::sync::Arc::new(super::RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]));
        p.artwork.applied = Some((
            selection.path.clone(),
            super::backdrop::ArtworkImages {
                original: image.clone(),
                original_bounds: [0, 0xffffff],
                blurred: std::sync::Arc::new(image::RgbaImage::new(1, 1)),
                light: image.clone(),
                dark: image,
                light_bounds: [0, 0xffffff],
                dark_bounds: [0, 0xffffff],
                sigma: selection.blur,
                mix: selection.mix,
            },
        ));
        p.state.applied.material = 0;
        assert!(!p.has_artwork(Route::Home));
        p.state.applied.material = 4;
        assert!(p.glass_active(Route::Home));
        p.state.applied.artwork.as_mut().unwrap().explicit = true;
        for material in 0..crate::theme::material::PICKER.len() {
            p.state.applied.material = material;
            assert!(p.has_artwork(Route::Home));
            assert_eq!(p.glass_active(Route::Home), material == 4);
        }
        p.state.applied.contrast = true;
        assert!(!p.has_artwork(Route::Home));
        p.state.applied.contrast = false;
        p.state.applied.artwork = None;
        assert!(!p.glass_active(Route::Home));
    }
    #[test]
    fn component_transparency_migrates_validates_and_roundtrips_with_appearance() {
        let mut p = Preferences::default();
        let original = p.state.applied.clone();
        let mut json = serde_json::to_value(&original).unwrap();
        json.as_object_mut()
            .unwrap()
            .remove("component_transparency");
        let migrated: super::Values = serde_json::from_value(json).unwrap();
        assert_eq!(migrated.component_transparency, 0);
        p.state.draft.component_transparency = 65;
        assert!(p.state.dirty(Appearance));
        p.commit(None).unwrap();
        let restored: super::Values =
            serde_json::from_value(serde_json::to_value(&p.state.applied).unwrap()).unwrap();
        assert_eq!(restored.component_transparency, 65);
        assert_eq!(restored.artwork, original.artwork);
        // Exercise the same disk-backed commit/restore path as Save, using an
        // isolated profile rather than touching the user's actual preferences.
        let dir = std::env::temp_dir().join(format!(
            "janus-component-transparency-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.json");
        p.state.draft.component_transparency = 80;
        p.commit(Some(Ok(path.clone()))).unwrap();
        let reopened = Preferences::restore(super::super::storage::read(&path));
        assert_eq!(reopened.state.applied.component_transparency, 80);
        assert_eq!(reopened.state.draft.component_transparency, 80);
        assert_eq!(reopened.state.applied.artwork, original.artwork);
        std::fs::remove_file(path.with_extension("lock")).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
        p.state.draft.component_transparency = 101;
        assert!(p.state.draft.validate(Appearance).is_err());
    }

    #[test]
    fn component_transparency_requires_cached_visible_artwork_in_all_materials() {
        let mut p = Preferences::default();
        let pth = p.state.applied.artwork.as_ref().unwrap().path.clone();
        let image = super::backdrop::load(&pth, default_blur(), default_mix()).unwrap();
        p.artwork.applied = Some((pth, image));
        p.state.applied.artwork.as_mut().unwrap().explicit = true;
        for t in [super::Tokens::LIGHT, super::Tokens::DARK] {
            for material in 0..crate::theme::material::PICKER.len() {
                p.state.applied.material = material;
                p.state.applied.contrast = false;
                p.state.applied.component_transparency = 0;
                let base = p.glass_style(Route::Home, t);
                assert_eq!(base.enabled, material == 4);
                assert_eq!(base.translucent(), material == 4);
                p.state.applied.component_transparency = 100;
                let glass = p.glass_style(Route::Home, t);
                assert_eq!(glass.enabled, material == 4);
                assert!(glass.translucent());
                assert!(glass.wallpaper().is_some());
                assert!(
                    glass.refraction.as_ref().unwrap().recipe.opacity() > 0.0,
                    "the selected preset must produce visible wallpaper"
                );
                assert!(
                    glass.fill(t, crate::theme::glass::Layer::Panel).a
                        < base.fill(t, crate::theme::glass::Layer::Panel).a
                );
                p.state.applied.contrast = true;
                assert!(!p.glass_style(Route::Home, t).translucent());
            }
        }
        p.state.applied.contrast = false;
        p.state.applied.artwork = None;
        assert!(
            !p.glass_style(Route::Home, super::Tokens::LIGHT)
                .translucent()
        );
    }

    #[test]
    fn older_background_preferences_get_default_blur_and_highlight() {
        let old: Selection = serde_json::from_str(r#"{"path":"old.png","opacity":20}"#).unwrap();
        assert_eq!(
            (old.blur, old.mix, old.rim),
            (default_blur(), default_mix(), default_rim())
        );
        let mut new = old;
        new.blur = 24;
        new.mix = 0;
        new.rim = 80;
        assert_eq!(
            serde_json::from_str::<Selection>(&serde_json::to_string(&new).unwrap()).unwrap(),
            new
        );
    }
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
        p.state.applied.artwork = None;
        p.state.draft.artwork = None;
        let path = PathBuf::from("fixture.png");
        let image = super::RenderImage::new(vec![image::Frame::new(image::RgbaImage::new(1, 1))]);
        let image = std::sync::Arc::new(image);
        p.artwork.picked = Some((
            path.clone(),
            super::backdrop::ArtworkImages {
                original: image.clone(),
                original_bounds: [0, 0xffffff],
                blurred: std::sync::Arc::new(image::RgbaImage::new(1, 1)),
                light: image.clone(),
                dark: image,
                light_bounds: [0, 0xffffff],
                dark_bounds: [0, 0xffffff],
                sigma: default_blur(),
                mix: default_mix(),
            },
        ));
        p.state.draft.material = 4;
        p.state.draft.artwork = Some(Selection {
            path,
            explicit: true,
            opacity: 50,
            blur: default_blur(),
            mix: default_mix(),
            rim: default_rim(),
        });
        assert!(p.has_artwork(Route::Settings));
        p.state.draft.artwork.as_mut().unwrap().mix = 10;
        assert!(p.image_for(&p.state.draft).is_none());
        p.state.draft.artwork.as_mut().unwrap().mix = default_mix();
        assert!(p.glass_active(Route::Settings));
        assert!(!p.has_artwork(Route::Home));
        assert!(!p.glass_active(Route::Home));
        p.commit(None).unwrap();
        p.artwork.commit(&p.state.applied);
        assert!(p.has_artwork(Route::Home));
        p.state.draft.contrast = true;
        assert!(!p.has_artwork(Route::Settings));
        assert!(!p.glass_active(Route::Settings));
        assert!(p.has_artwork(Route::Home));
        p.state.draft.artwork = None;
        p.commit(None).unwrap();
        p.artwork.commit(&p.state.applied);
        assert!(!p.has_artwork(Route::Home));
        assert!(!p.glass_active(Route::Home));
    }
    #[test]
    fn staged_image_is_local_to_appearance() {
        let mut p = Preferences::default();
        p.state.applied.artwork = None;
        p.state.draft.artwork = None;
        let selection = Selection {
            path: PathBuf::from("sample.png"),
            explicit: true,
            opacity: 20,
            blur: default_blur(),
            mix: default_mix(),
            rim: default_rim(),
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
