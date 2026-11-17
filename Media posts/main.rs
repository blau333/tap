mod media;

use leptos::*;
use media::*;

/// Карточка поста в стиле ленты: автор, текст, медиа, подвал с голосами и комментариями.
#[component]
fn PostCard(
    #[prop(into)] author: String,
    #[prop(into)] text: String,
    #[prop(optional)] media: Vec<Media>,
    #[prop(default = 0)] votes: i32,
    #[prop(default = 0)] comments: u32,
) -> impl IntoView {
    view! {
        <article class="post-card">
            <header class="post-head">
                <span class="post-author">{format!("@{author}")}</span>
                <button class="icon-btn" aria-label="В закладки">
                    <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2">
                        <path d="M6 4h12v17l-6-4-6 4z"/>
                    </svg>
                </button>
            </header>
            <p class="post-text">{text}</p>
            <MediaView media=media/>
            <footer class="post-foot">
                <span class="votes">
                    <span class="vote-up">"▲ " {votes}</span>
                    <span class="vote-down">"▽"</span>
                </span>
                <span class="comments">"○ " {comments}</span>
            </footer>
        </article>
    }
}

#[component]
fn App() -> impl IntoView {
    // Нужен один раз на всё приложение: при старте нового трека остальные встают на паузу.
    provide_player_hub();

    let demo = vec![
        Media::Audio {
            url: "/media/track.mp3".into(),
            title: "Название трека".into(),
            artist: "Исполнитель".into(),
            cover: None,
            duration: 187.0,
        },
        Media::Voice {
            url: "/media/voice.ogg".into(),
            duration: 14.0,
            waveform: vec![],
        },
    ];

    view! {
        <main class="feed">
            <PostCard author="developer" text="привет" media=demo votes=1 comments=0/>
            <PostCard
                author="developer"
                text="фото и файл"
                media=vec![
                    Media::Image { url: "/media/1.jpg".into(), alt: None },
                    Media::Image { url: "/media/2.jpg".into(), alt: None },
                    Media::File { url: "/media/doc.pdf".into(), name: "отчёт.pdf".into(), size_bytes: 482_000 },
                ]
            />
        </main>
    }
}

fn main() {
    mount_to_body(App);
}
