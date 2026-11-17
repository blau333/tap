//! Медиа-компоненты для постов: музыка, голосовые, видео, изображения, файлы.
//!
//! Использование:
//! ```ignore
//! provide_player_hub();                       // один раз в корне приложения
//! view! { <MediaView media=post.media/> }     // внутри карточки поста
//! ```
//! Формат данных (serde, удобно хранить в БД / отдавать из API):
//! `{"kind":"voice","url":"...","duration":14.0,"waveform":[20,45,...]}`

use leptos::*;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, MouseEvent};

// ───────────────────────── Модель ─────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Media {
    Image {
        url: String,
        alt: Option<String>,
    },
    Video {
        url: String,
        poster: Option<String>,
    },
    Audio {
        url: String,
        title: String,
        artist: String,
        cover: Option<String>,
        duration: f64,
    },
    Voice {
        url: String,
        duration: f64,
        /// Высоты столбиков 0..=100. Пусто — нарисуем заглушку.
        waveform: Vec<u8>,
    },
    File {
        url: String,
        name: String,
        size_bytes: u64,
    },
}

// ───────────────────────── Утилиты ─────────────────────────

pub fn fmt_time(secs: f64) -> String {
    let s = if secs.is_finite() && secs > 0.0 { secs as u64 } else { 0 };
    format!("{}:{:02}", s / 60, s % 60)
}

fn fmt_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} Б")
    } else if b < KB * KB {
        format!("{:.0} КБ", b / KB)
    } else {
        format!("{:.1} МБ", b / (KB * KB))
    }
}

fn placeholder_wave(n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| {
            let x = i as f64;
            (30.0 + 35.0 * (x * 0.9).sin().abs() + 20.0 * (x * 0.37).cos().abs()) as u8
        })
        .collect()
}

/// Доля (0..1), куда кликнули внутри элемента — для перемотки.
fn click_ratio(ev: &MouseEvent) -> f64 {
    let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<HtmlElement>().ok()) else {
        return 0.0;
    };
    let rect = el.get_bounding_client_rect();
    if rect.width() <= 0.0 {
        return 0.0;
    }
    ((ev.client_x() as f64 - rect.left()) / rect.width()).clamp(0.0, 1.0)
}

// ───────────────────────── Плеер (общая логика) ─────────────────────────

/// Контекст: какой трек играет сейчас. Остальные автоматически ставятся на паузу.
#[derive(Clone, Copy)]
pub struct PlayerHub(pub RwSignal<Option<String>>);

pub fn provide_player_hub() {
    provide_context(PlayerHub(create_rw_signal(None)));
}

#[derive(Clone, Copy)]
pub struct Player {
    audio: NodeRef<html::Audio>,
    id: StoredValue<String>,
    hub: Option<PlayerHub>,
    playing: RwSignal<bool>,
    current: RwSignal<f64>,
    total: RwSignal<f64>,
    rate: RwSignal<f64>,
}

impl Player {
    fn new(url: &str, duration: f64) -> Self {
        let audio = create_node_ref::<html::Audio>();
        let id = store_value(url.to_string());
        let hub = use_context::<PlayerHub>();

        if let Some(h) = hub {
            create_effect(move |_| {
                let active = h.0.get();
                if active.as_deref() != Some(id.get_value().as_str()) {
                    if let Some(a) = audio.get_untracked() {
                        if !a.paused() {
                            let _ = a.pause();
                        }
                    }
                }
            });
        }

        Self {
            audio,
            id,
            hub,
            playing: create_rw_signal(false),
            current: create_rw_signal(0.0),
            total: create_rw_signal(duration),
            rate: create_rw_signal(1.0),
        }
    }

    fn progress(&self) -> f64 {
        let t = self.total.get();
        if t > 0.0 {
            (self.current.get() / t).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    fn toggle(&self) {
        let Some(a) = self.audio.get_untracked() else { return };
        if a.paused() {
            if let Some(h) = self.hub {
                h.0.set(Some(self.id.get_value()));
            }
            let _ = a.play();
        } else {
            let _ = a.pause();
        }
    }

    fn seek(&self, ratio: f64) {
        let total = self.total.get_untracked();
        if total <= 0.0 {
            return;
        }
        if let Some(a) = self.audio.get_untracked() {
            a.set_current_time(ratio.clamp(0.0, 1.0) * total);
            self.current.set(ratio.clamp(0.0, 1.0) * total);
        }
    }

    fn cycle_rate(&self) {
        let next = match self.rate.get_untracked() {
            r if r < 1.25 => 1.5,
            r if r < 1.75 => 2.0,
            _ => 1.0,
        };
        self.rate.set(next);
        if let Some(a) = self.audio.get_untracked() {
            a.set_playback_rate(next);
        }
    }
}

fn audio_tag(p: Player, url: String) -> impl IntoView {
    view! {
        <audio
            node_ref=p.audio
            src=url
            preload="metadata"
            on:timeupdate=move |_| {
                if let Some(a) = p.audio.get_untracked() {
                    p.current.set(a.current_time());
                }
            }
            on:loadedmetadata=move |_| {
                if let Some(a) = p.audio.get_untracked() {
                    let d = a.duration();
                    if d.is_finite() && d > 0.0 {
                        p.total.set(d);
                    }
                }
            }
            on:play=move |_| p.playing.set(true)
            on:pause=move |_| p.playing.set(false)
            on:ended=move |_| {
                p.playing.set(false);
                p.current.set(0.0);
            }
        ></audio>
    }
}

#[component]
fn PlayButton(p: Player) -> impl IntoView {
    view! {
        <button
            class="play-btn"
            class:is-playing=move || p.playing.get()
            aria-label=move || if p.playing.get() { "Пауза" } else { "Воспроизвести" }
            on:click=move |_| p.toggle()
        >
            {move || if p.playing.get() {
                view! {
                    <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor">
                        <path d="M7 5h3.5v14H7zM13.5 5H17v14h-3.5z"/>
                    </svg>
                }.into_view()
            } else {
                view! {
                    <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor">
                        <path d="M8 5v14l11-7z"/>
                    </svg>
                }.into_view()
            }}
        </button>
    }
}

// ───────────────────────── Музыка ─────────────────────────

#[component]
pub fn AudioPlayer(
    #[prop(into)] url: String,
    #[prop(into)] title: String,
    #[prop(into)] artist: String,
    #[prop(optional, into)] cover: Option<String>,
    #[prop(default = 0.0)] duration: f64,
) -> impl IntoView {
    let p = Player::new(&url, duration);

    let cover_view = match cover {
        Some(src) => view! { <img class="track-cover" src=src alt="" loading="lazy"/> }.into_view(),
        None => view! {
            <div class="track-cover track-cover--empty">
                <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="1.8">
                    <path d="M9 18V6l10-2v12"/><circle cx="6.5" cy="18" r="2.5"/><circle cx="16.5" cy="16" r="2.5"/>
                </svg>
            </div>
        }
        .into_view(),
    };

    view! {
        <div class="media media-audio">
            {audio_tag(p, url)}
            {cover_view}
            <div class="track-body">
                <div class="track-title">{title}</div>
                <div class="track-artist">{artist}</div>
                <div class="seek" on:click=move |ev| p.seek(click_ratio(&ev))>
                    <div class="seek-fill" style:width=move || format!("{}%", p.progress() * 100.0)></div>
                </div>
                <div class="time">
                    {move || fmt_time(p.current.get())} " / " {move || fmt_time(p.total.get())}
                </div>
            </div>
            <PlayButton p=p/>
        </div>
    }
}

// ───────────────────────── Голосовое сообщение ─────────────────────────

#[component]
pub fn VoiceMessage(
    #[prop(into)] url: String,
    #[prop(default = 0.0)] duration: f64,
    #[prop(optional)] waveform: Vec<u8>,
) -> impl IntoView {
    let p = Player::new(&url, duration);

    let wave = if waveform.is_empty() { placeholder_wave(44) } else { waveform };
    let n = wave.len() as f64;
    let bars = wave
        .into_iter()
        .enumerate()
        .map(|(i, h)| {
            let pos = (i as f64 + 0.5) / n;
            view! {
                <span
                    class="wave-bar"
                    class:played=move || pos <= p.progress()
                    style=format!("height:{}%", h.clamp(10, 100))
                ></span>
            }
        })
        .collect_view();

    view! {
        <div class="media media-voice">
            {audio_tag(p, url)}
            <PlayButton p=p/>
            <div class="wave" on:click=move |ev| p.seek(click_ratio(&ev))>
                {bars}
            </div>
            <span class="time time--voice">
                {move || if p.playing.get() || p.current.get() > 0.0 {
                    fmt_time(p.current.get())
                } else {
                    fmt_time(p.total.get())
                }}
            </span>
            <button class="rate-btn" aria-label="Скорость" on:click=move |_| p.cycle_rate()>
                {move || format!("{}×", p.rate.get())}
            </button>
        </div>
    }
}

// ───────────────────────── Видео ─────────────────────────

#[component]
pub fn VideoPlayer(
    #[prop(into)] url: String,
    #[prop(optional, into)] poster: Option<String>,
) -> impl IntoView {
    view! {
        <div class="media media-video">
            <video src=url poster=poster controls=true playsinline="true" preload="metadata"></video>
        </div>
    }
}

// ───────────────────────── Изображения ─────────────────────────

#[component]
pub fn ImageGrid(images: Vec<(String, Option<String>)>) -> impl IntoView {
    let total = images.len();
    let shown: Vec<_> = images.into_iter().take(4).collect();
    let class = format!("media media-images grid-{}", shown.len());

    let tiles = shown
        .into_iter()
        .enumerate()
        .map(|(i, (url, alt))| {
            let more = (i == 3 && total > 4).then(|| total - 4);
            view! {
                <figure class="img-tile">
                    <img src=url alt=alt.unwrap_or_default() loading="lazy"/>
                    {more.map(|n| view! { <figcaption class="img-more">{format!("+{n}")}</figcaption> })}
                </figure>
            }
        })
        .collect_view();

    view! { <div class=class>{tiles}</div> }
}

// ───────────────────────── Файл ─────────────────────────

#[component]
pub fn FileAttachment(
    #[prop(into)] url: String,
    #[prop(into)] name: String,
    size_bytes: u64,
) -> impl IntoView {
    view! {
        <a class="media media-file" href=url download=name.clone()>
            <span class="file-icon">
                <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.8">
                    <path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5"/>
                </svg>
            </span>
            <span class="file-meta">
                <span class="file-name">{name}</span>
                <span class="file-size">{fmt_size(size_bytes)}</span>
            </span>
        </a>
    }
}

// ───────────────────────── Диспетчер ─────────────────────────

/// Рисует все вложения поста: сначала сетка изображений, затем остальное по порядку.
#[component]
pub fn MediaView(media: Vec<Media>) -> impl IntoView {
    if media.is_empty() {
        return ().into_view();
    }

    let mut images = Vec::new();
    let mut rest = Vec::new();
    for m in media {
        match m {
            Media::Image { url, alt } => images.push((url, alt)),
            other => rest.push(other),
        }
    }

    let image_block = (!images.is_empty()).then(|| view! { <ImageGrid images=images/> });

    let rest = rest
        .into_iter()
        .map(|m| match m {
            Media::Audio { url, title, artist, cover, duration } => {
                view! { <AudioPlayer url=url title=title artist=artist cover=cover duration=duration/> }.into_view()
            }
            Media::Voice { url, duration, waveform } => {
                view! { <VoiceMessage url=url duration=duration waveform=waveform/> }.into_view()
            }
            Media::Video { url, poster } => view! { <VideoPlayer url=url poster=poster/> }.into_view(),
            Media::File { url, name, size_bytes } => {
                view! { <FileAttachment url=url name=name size_bytes=size_bytes/> }.into_view()
            }
            Media::Image { .. } => ().into_view(),
        })
        .collect_view();

    view! { <div class="post-media">{image_block}{rest}</div> }.into_view()
}
