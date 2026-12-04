use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, Multipart, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt::Write,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

type Db = Arc<Mutex<Connection>>;
type Answers = BTreeMap<String, String>;
type Result<T> = std::result::Result<T, AppError>;

const QUESTIONS: [(&str, &str); 9] = [
    ("nickname", "呼ばれたい名前・ニックネーム"),
    ("personality", "自分の性格をひと言で表すと？"),
    ("values", "人生で大切にしていることは？"),
    ("strengths", "自分の得意なことは？"),
    ("weaknesses", "苦手なこと・つい避けることは？"),
    ("humor", "どんなことで笑う？"),
    ("conflict", "意見が合わないときどうする？"),
    ("dream", "これからやってみたいことは？"),
    ("appearance", "外見・雰囲気（任意）"),
];
const GENRES: &[&str] = &[
    "日常コメディ",
    "恋愛",
    "SF・宇宙",
    "ファンタジー",
    "ミステリー",
    "ホラー",
    "青春・学園",
    "歴史・時代劇",
    "異世界転生",
    "ビジネス",
    "心理ドラマ",
    "完全おまかせ",
];
const RELATIONSHIPS: &[&str] = &[
    "友達",
    "恋人",
    "夫婦",
    "家族",
    "初対面",
    "ライバル",
    "仕事仲間",
    "その他（自由入力）",
];
const MOODS: &[&str] = &["爆笑", "感動", "カオス", "シリアス"];

struct AppError(StatusCode, &'static str);

impl From<rusqlite::Error> for AppError {
    fn from(error: rusqlite::Error) -> Self {
        eprintln!("{error}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "保存先にアクセスできませんでした。",
        )
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (
            self.0,
            page(
                "お知らせ",
                &format!("<h1>{}</h1><a href='/'>マイページへ</a>", self.1),
            ),
        )
            .into_response()
    }
}

fn invalid(message: &'static str) -> AppError {
    AppError(StatusCode::BAD_REQUEST, message)
}

#[derive(Serialize, Deserialize)]
struct Backup {
    #[serde(default = "backup_version")]
    version: u8,
    answers: Answers,
}
fn backup_version() -> u8 {
    1
}

fn esc(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn page(title: &str, body: &str) -> Html<String> {
    layout(title, body, false)
}

fn layout(title: &str, body: &str, feed: bool) -> Html<String> {
    let center = if feed {
        r#"<a class="brand feed-brand" href="/works">本棚</a>"#
    } else {
        r#"<a class="brand" href="/">PERSONA<span class="dot">.</span></a>"#
    };
    let action = if feed {
        r#"<a class="header-post" href="/works/new">保存する</a>"#
    } else {
        ""
    };
    Html(format!(
        r##"<!doctype html><html lang="ja"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="robots" content="noindex,nofollow"><meta name="theme-color" content="#122447"><title>{} | PERSONA</title>
<link rel="stylesheet" href="/style.css"></head><body><div class="shell">
<header class="site-header">
<details class="site-menu"><summary>☰ メニュー</summary>
<nav aria-label="メイン"><a href="/">トップ</a><a href="/works">自分の本棚</a><a href="/personas">自分のペルソナ</a></nav>
</details>{center}{action}</header>
<main>{body}</main></div></body></html>"##,
        esc(title)
    ))
}

fn browser(headers: &HeaderMap) -> Option<Uuid> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().strip_prefix("persona="))
        .find_map(|value| Uuid::parse_str(value).ok())
}

async fn session(mut request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let mut cookie = None;
    if browser(request.headers()).is_none() {
        if request.method() != axum::http::Method::GET {
            return invalid("ページを開き直してからもう一度お試しください。").into_response();
        }
        let id = Uuid::new_v4();
        let secure = if std::env::var_os("RENDER").is_some() {
            "; Secure"
        } else {
            ""
        };
        cookie = Some(format!(
            "persona={id}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000{secure}"
        ));
        request
            .headers_mut()
            .append(header::COOKIE, format!("persona={id}").parse().unwrap());
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    if let Some(cookie) = cookie {
        headers.append(header::SET_COOKIE, cookie.parse().unwrap());
    }
    headers.insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    response
}

fn owner(headers: &HeaderMap) -> String {
    browser(headers).expect("session middleware").to_string()
}

fn read_answers(db: &Db, owner: &str) -> Result<Answers> {
    let raw: Option<String> = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT answers FROM profiles WHERE owner = ?1",
            [owner],
            |row| row.get(0),
        )
        .optional()?;
    raw.map(|raw| {
        serde_json::from_str(&raw).map_err(|_| {
            AppError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "プロフィールを読み込めませんでした。",
            )
        })
    })
    .unwrap_or_else(|| Ok(Answers::new()))
}

fn save_answers(db: &Db, owner: &str, answers: Answers) -> Result<()> {
    let answers: Answers = QUESTIONS
        .iter()
        .filter_map(|(key, _)| {
            answers
                .get(*key)
                .map(|value| (key.to_string(), value.chars().take(20000).collect()))
        })
        .collect();
    db.lock().unwrap().execute(
        "INSERT INTO profiles VALUES (?1, ?2) ON CONFLICT(owner) DO UPDATE SET answers = excluded.answers",
        params![owner, serde_json::to_string(&answers).unwrap()],
    )?;
    Ok(())
}

fn profile_text(answers: &Answers) -> String {
    let mut result = "PERSONA / 共有用プロフィール".to_owned();
    for (key, label) in QUESTIONS {
        let answer = answers
            .get(key)
            .map(String::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("未回答");
        write!(result, "\n\n{label}\n{answer}").unwrap();
    }
    result
}

fn tile(path: &str, title: &str, caption: &str) -> String {
    format!("<a class='tile' href='{path}'><strong>{title}</strong><span>{caption}</span></a>")
}

async fn home() -> Html<String> {
    let tiles = [
        tile("/personas", "ペルソナを作る", "物語に登場する人物を登録"),
        tile("/story/cast", "２人で物語を作る", "登場人物とお題を選ぶ"),
        tile("/works", "自分の本棚", "保存した小説を読む"),
    ]
    .join("");
    page(
        "マイページ",
        &format!(
            "<h1>今日は何をする？</h1><div class='grid'>{tiles}</div><nav class='home-links' aria-label='プロフィール設定'><a href='/profile'>自分のプロフィール</a><a href='/profile/export'>プロフィール抽出</a><a href='/backup'>プロフィールのバックアップ</a></nav>"
        ),
    )
}

async fn edit_profile(State(db): State<Db>, headers: HeaderMap) -> Result<Html<String>> {
    let answers = read_answers(&db, &owner(&headers))?;
    let mut html = "<h1>PERSONAを作る</h1><form method='post'>".to_owned();
    for (index, (key, label)) in QUESTIONS.iter().enumerate() {
        let answer = answers.get(*key).map(String::as_str).unwrap_or_default();
        write!(html, "<div class='question'><label for='{key}'>{}. {label}</label><textarea id='{key}' name='{key}' maxlength='20000'>{}</textarea></div>", index + 1, esc(answer)).unwrap();
    }
    html.push_str("<button class='btn'>保存して確認する</button></form>");
    Ok(page("PERSONA編集", &html))
}

async fn update_profile(
    State(db): State<Db>,
    headers: HeaderMap,
    Form(answers): Form<Answers>,
) -> Result<Redirect> {
    save_answers(&db, &owner(&headers), answers)?;
    Ok(Redirect::to("/profile/export"))
}

async fn export_profile(State(db): State<Db>, headers: HeaderMap) -> Result<Html<String>> {
    let profile = profile_text(&read_answers(&db, &owner(&headers))?);
    Ok(page(
        "PERSONA抽出",
        &format!(
            "<h1>PERSONA抽出</h1><p>共有したい内容を選択してコピーできます。</p><textarea class='copy' readonly aria-label='共有用プロフィール'>{}</textarea><div class='actions'><a class='btn secondary' href='/profile'>回答を編集する</a><a class='btn' href='/story'>ふたりのSTORYへ</a></div>",
            esc(&profile)
        ),
    ))
}

fn select(name: &str, label: &str, values: &[&str]) -> String {
    let options: String = values
        .iter()
        .map(|value| format!("<option>{}</option>", esc(value)))
        .collect();
    format!(
        "<label for='{name}'>{label}</label><select name='{name}' id='{name}'>{options}</select>"
    )
}

#[derive(Default, Deserialize)]
struct Cast {
    #[serde(default)]
    first: String,
    #[serde(default)]
    second: String,
}

impl Cast {
    fn ids(&self) -> Result<[Option<i64>; 2]> {
        let parse = |value: &str| {
            if value.is_empty() {
                return Ok(None);
            }
            value
                .parse::<i64>()
                .map(Some)
                .map_err(|_| invalid("登場人物を選び直してください。"))
        };
        let ids = [parse(&self.first)?, parse(&self.second)?];
        if ids[0].is_some() && ids[0] == ids[1] {
            return Err(invalid("別々のペルソナを選んでください。"));
        }
        Ok(ids)
    }
}

fn personal_persona(db: &Connection, id: i64, viewer: &str) -> Result<(String, String)> {
    db.query_row(
        "SELECT name, description FROM personas WHERE id = ?1 AND owner = ?2",
        params![id, viewer],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()?
    .ok_or(AppError(
        StatusCode::NOT_FOUND,
        "ペルソナが見つかりませんでした。",
    ))
}

fn persona_text((name, description): (String, String)) -> String {
    format!("名前：{name}\n{description}")
}

fn cast_selects(db: &Connection, cast: &Cast, required: bool, viewer: &str) -> Result<String> {
    let selected = cast.ids()?;
    for id in selected.into_iter().flatten() {
        personal_persona(db, id, viewer)?;
    }
    let mut query =
        db.prepare("SELECT id, name FROM personas WHERE owner = ?1 ORDER BY name, id")?;
    let options = query
        .query_map([viewer], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut html = String::new();
    let required_attr = if required { "required" } else { "" };
    for (index, field) in ["first", "second"].into_iter().enumerate() {
        let empty = if required {
            "選んでください"
        } else {
            "指定しない"
        };
        write!(html, "<label for='{field}'>{}人目のペルソナ</label><select name='{field}' id='{field}' {required_attr}><option value=''>{empty}</option>", index + 1).unwrap();
        for (id, name) in &options {
            let marker = if selected[index] == Some(*id) {
                " selected"
            } else {
                ""
            };
            write!(html, "<option value='{id}'{marker}>{}</option>", esc(name)).unwrap();
        }
        html.push_str("</select>");
    }
    Ok(html)
}

fn story_form(fields: &str, cast_mode: bool) -> Html<String> {
    let own = if cast_mode {
        ""
    } else {
        " aria-current='page'"
    };
    let cast = if cast_mode {
        " aria-current='page'"
    } else {
        ""
    };
    page(
        "ふたりのSTORY",
        &format!(
            "<h1>ふたりのSTORY</h1><nav class='feed-tabs' aria-label='登場人物の組み合わせ'><a href='/story'{own}>自分とペルソナ</a><a href='/story/cast'{cast}>ペルソナ同士</a></nav><form method='post' action='/story'>{fields}{}<label for='relationship_other'>関係性の自由入力（任意）</label><input name='relationship_other' id='relationship_other' maxlength='160'>{}{}<label for='scene'>シチュエーション（任意）</label><textarea name='scene' id='scene' maxlength='2000'></textarea><button class='btn'>AI用プロンプトを作る</button></form>",
            select("relationship", "ふたりの関係性", RELATIONSHIPS),
            select("genre", "ジャンル", GENRES),
            select("mood", "物語の雰囲気", MOODS)
        ),
    )
}

async fn story() -> Html<String> {
    story_form(
        "<label for='partner'>相手のPERSONA</label><textarea id='partner' name='partner' required maxlength='20000'></textarea><a class='back' href='/personas'>自分のペルソナを見る</a>",
        false,
    )
}

async fn story_cast(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(cast): Query<Cast>,
) -> Result<Html<String>> {
    let fields = cast_selects(&db.lock().unwrap(), &cast, true, &owner(&headers))?;
    Ok(story_form(
        &format!(
            "{}<a class='back' href='/personas/new'>ペルソナを追加する</a>",
            fields
        ),
        true,
    ))
}

#[derive(Deserialize)]
struct Story {
    #[serde(default)]
    partner: String,
    #[serde(default)]
    first: String,
    #[serde(default)]
    second: String,
    relationship: String,
    relationship_other: String,
    genre: String,
    mood: String,
    scene: String,
}

async fn story_prompt(
    State(db): State<Db>,
    headers: HeaderMap,
    Form(story): Form<Story>,
) -> Result<Html<String>> {
    let cast = Cast {
        first: story.first,
        second: story.second,
    };
    let [first, second] = cast.ids()?;
    if first.is_some() && second.is_none() {
        return Err(invalid("２人目のペルソナを選んでください。"));
    }
    let profile = match first {
        Some(id) => persona_text(personal_persona(&db.lock().unwrap(), id, &owner(&headers))?),
        None => profile_text(&read_answers(&db, &owner(&headers))?),
    };
    let partner = match second {
        Some(id) => persona_text(personal_persona(&db.lock().unwrap(), id, &owner(&headers))?),
        None => required(&story.partner, 20000)?.to_owned(),
    };
    let relationship = if story.relationship == "その他（自由入力）" {
        story.relationship_other.chars().take(160).collect()
    } else {
        story.relationship
    };
    let scene: String = story.scene.chars().take(2000).collect();
    let prompt = format!(
        "以下の2人のPERSONAを参考に、{}の創作ストーリーを日本語で書いてください。本人の発言や行動を保証するものではありません。\n\n【１人目】\n{profile}\n\n【２人目】\n{partner}\n\n【ふたりの関係性】\n{relationship}\n\n【雰囲気】\n{}\n\n【シチュエーション】\n{}\n\nふたりの個性が自然に表れる物語にしてください。印象的なタイトルを付け、物語の展開でタイトルの意味を回収してください。自然な伏線を仕込み、回収できるものを回収してください。最後に短い次回予告を付け、続編では予告や未回収の伏線を活かしてください。",
        story.genre,
        story.mood,
        if scene.trim().is_empty() {
            "おまかせ"
        } else {
            &scene
        }
    );
    let number = |id: Option<i64>| id.map(|id| id.to_string()).unwrap_or_default();
    let post_url = format!(
        "/works/new?first={}&amp;second={}",
        number(first),
        number(second)
    );
    Ok(page(
        "AI用プロンプト",
        &format!(
            "<h1>AI用プロンプト</h1><p>コピーしてAIに渡し、できあがった小説を自分の本棚に保存できます。</p><textarea class='copy' readonly aria-label='AI用プロンプト'>{}</textarea><a href='{post_url}' class='btn'>できた小説を保存する</a>",
            esc(&prompt)
        ),
    ))
}

async fn backup_page() -> Html<String> {
    page(
        "バックアップ",
        "<h1>バックアップ</h1><a class='btn secondary' href='/backup/download'>バックアップを保存</a><form method='post' enctype='multipart/form-data'><label for='backup'>バックアップから復元</label><input type='file' id='backup' name='backup' accept='.json,application/json' required><label class='check'><input type='checkbox' name='confirm' value='yes' required>現在の回答を上書きする</label><button class='btn'>復元する</button></form>",
    )
}

async fn download_backup(State(db): State<Db>, headers: HeaderMap) -> Result<Response> {
    let data = Backup {
        version: 1,
        answers: read_answers(&db, &owner(&headers))?,
    };
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=persona-backup.json",
            ),
        ],
        serde_json::to_string_pretty(&data).unwrap(),
    )
        .into_response())
}

async fn restore_backup(
    State(db): State<Db>,
    headers: HeaderMap,
    mut form: Multipart,
) -> Result<Redirect> {
    let error = || invalid("バックアップと確認欄を確認してください。");
    let mut backup: Option<Backup> = None;
    let mut confirmed = false;
    while let Some(field) = form.next_field().await.map_err(|_| error())? {
        match field.name() {
            Some("backup") => {
                let bytes = field.bytes().await.map_err(|_| error())?;
                backup = Some(serde_json::from_slice(&bytes).map_err(|_| error())?);
            }
            Some("confirm") => confirmed = field.text().await.map_err(|_| error())? == "yes",
            _ => {}
        }
    }
    let data = backup
        .filter(|data| confirmed && data.version == 1)
        .ok_or_else(error)?;
    save_answers(&db, &owner(&headers), data.answers)?;
    Ok(Redirect::to("/profile/export"))
}

fn required(value: &str, max: usize) -> Result<&str> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max {
        return Err(invalid("入力が空か、文字数の上限を超えています。"));
    }
    Ok(value)
}

async fn new_persona() -> Html<String> {
    page(
        "ペルソナ登録",
        "<h1>ペルソナを作る</h1><p class='lead'>物語に登場させたい人物の設定を登録します。</p><form method='post'><label for='name'>名前</label><input id='name' name='name' maxlength='60' required><label for='description'>紹介・性格・口調</label><textarea id='description' name='description' maxlength='3000' required></textarea><button class='btn'>保存する</button></form>",
    )
}

#[derive(Deserialize)]
struct PersonaForm {
    name: String,
    description: String,
}

async fn save_persona(
    State(db): State<Db>,
    headers: HeaderMap,
    Form(form): Form<PersonaForm>,
) -> Result<Redirect> {
    let name = required(&form.name, 60)?;
    let description = required(&form.description, 3000)?;
    db.lock().unwrap().execute(
        "INSERT INTO personas(owner, name, description) VALUES (?1, ?2, ?3)",
        params![owner(&headers), name, description],
    )?;
    Ok(Redirect::to("/personas"))
}

async fn personas(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(paging): Query<FeedQuery>,
) -> Result<Html<String>> {
    let page_number = i64::from(paging.page.unwrap_or(1).max(1));
    let db = db.lock().unwrap();
    let viewer = owner(&headers);
    let mut query = db.prepare(
        "SELECT id, name, description FROM personas WHERE owner = ?1 ORDER BY id DESC LIMIT 31 OFFSET ?2",
    )?;
    let mut html =
        "<h1>自分のペルソナ</h1><a class='btn secondary' href='/personas/new'>ペルソナを作る</a>"
            .to_owned();
    let mut rows = query.query(params![viewer, (page_number - 1) * 30])?;
    let mut count = 0;
    while count < 30 {
        let Some(row) = rows.next()? else { break };
        count += 1;
        let id: i64 = row.get(0)?;
        let name: String = row.get(1)?;
        let description: String = row.get(2)?;
        write!(html, "<article class='panel'><h2><a href='/personas/{id}'>{}</a></h2><p class='text'>{}</p><a class='btn secondary' href='/personas/{id}'>登場する小説を見る</a>", esc(&name), esc(&description)).unwrap();
        html.push_str("</article>");
    }
    if count == 0 {
        html.push_str("<p>ペルソナはまだありません。</p>");
    }
    if page_number > 1 {
        write!(
            html,
            "<a class='btn secondary' href='/personas?page={}'>前のページ</a>",
            page_number - 1
        )
        .unwrap();
    }
    if rows.next()?.is_some() {
        write!(
            html,
            "<a class='btn secondary' href='/personas?page={}'>次のページ</a>",
            page_number + 1
        )
        .unwrap();
    }
    Ok(page("ペルソナ一覧", &html))
}

async fn persona_page(
    State(db): State<Db>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Query(query): Query<FeedQuery>,
) -> Result<Html<String>> {
    const LIMIT: i64 = 30;
    let page_number = i64::from(query.page.unwrap_or(1).max(1));
    let db = db.lock().unwrap();
    let viewer = owner(&headers);
    let (name, description) = personal_persona(&db, id, &viewer)?;
    let mut html = format!(
        "<a class='back' href='/personas'>← ペルソナ一覧</a><h1>{}</h1><p class='text'>{}</p><a class='btn' href='/personas/{id}/story'>自分と物語を作る</a><a class='btn secondary' href='/story/cast?first={id}'>別のペルソナと物語を作る</a><h2>登場する小説</h2>",
        esc(&name),
        esc(&description)
    );
    let mut statement = db.prepare(
        "SELECT w.id, w.title, substr(w.body, 1, 110) FROM work_personas p
         JOIN works w ON w.id = p.work_id WHERE p.persona_id = ?1 AND w.owner = ?2
         ORDER BY w.id DESC LIMIT ?3 OFFSET ?4",
    )?;
    let mut rows = statement.query(params![id, viewer, LIMIT + 1, (page_number - 1) * LIMIT])?;
    let mut count = 0;
    while count < LIMIT {
        let Some(row) = rows.next()? else { break };
        count += 1;
        let work_id: i64 = row.get(0)?;
        let title: String = row.get(1)?;
        let excerpt: String = row.get(2)?;
        write!(html, "<article class='feed-work'><a href='/works/{work_id}'><h3>{}</h3><p class='text'>{}</p></a></article>", esc(&title), esc(&excerpt)).unwrap();
    }
    if count == 0 {
        html.push_str("<p>このペルソナが登場する小説はまだありません。</p>");
    }
    html.push_str("<nav class='feed-pages' aria-label='ページ移動'>");
    if page_number > 1 {
        write!(
            html,
            "<a href='/personas/{id}?page={}'>前のページ</a>",
            page_number - 1
        )
        .unwrap();
    }
    if rows.next()?.is_some() {
        write!(
            html,
            "<a href='/personas/{id}?page={}'>次のページ</a>",
            page_number + 1
        )
        .unwrap();
    }
    html.push_str("</nav>");
    write!(html, "<form method='post' action='/personas/{id}/remove'><label class='check'><input type='checkbox' required>このペルソナを削除する</label><button class='btn secondary'>削除</button></form>").unwrap();
    Ok(page(&name, &html))
}

async fn persona_story(
    State(db): State<Db>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Html<String>> {
    let (name, _) = personal_persona(&db.lock().unwrap(), id, &owner(&headers))?;
    Ok(story_form(
        &format!(
            "<p>相手のペルソナ {}</p><input type='hidden' name='second' value='{id}'>",
            esc(&name)
        ),
        false,
    ))
}

async fn remove_persona(
    State(db): State<Db>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Redirect> {
    db.lock().unwrap().execute(
        "DELETE FROM personas WHERE id = ?1 AND owner = ?2",
        params![id, owner(&headers)],
    )?;
    Ok(Redirect::to("/personas"))
}

async fn new_work(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(cast): Query<Cast>,
) -> Result<Html<String>> {
    let fields = cast_selects(&db.lock().unwrap(), &cast, false, &owner(&headers))?;
    Ok(page(
        "小説保存",
        &format!(
            "<h1>小説を保存する</h1><p class='lead'>AIで作った小説を貼り付けると、このブラウザから本棚で読めます。</p><form method='post'><label for='title'>タイトル</label><input id='title' name='title' maxlength='100' required><label for='body'>本文</label><textarea class='copy' id='body' name='body' maxlength='20000' required></textarea>{fields}<button class='btn'>保存する</button></form>"
        ),
    ))
}

#[derive(Deserialize)]
struct Work {
    #[serde(default)]
    first: String,
    #[serde(default)]
    second: String,
    title: String,
    body: String,
}

async fn save_work(
    State(db): State<Db>,
    headers: HeaderMap,
    Form(work): Form<Work>,
) -> Result<Redirect> {
    let title = required(&work.title, 100)?;
    let body = required(&work.body, 20000)?;
    let cast = Cast {
        first: work.first,
        second: work.second,
    }
    .ids()?;
    let mut db = db.lock().unwrap();
    let transaction = db.transaction()?;
    transaction.execute(
        "INSERT INTO works (owner, title, body) VALUES (?1, ?2, ?3)",
        params![owner(&headers), title, body],
    )?;
    let id = transaction.last_insert_rowid();
    set_work_cast(&transaction, id, cast, &owner(&headers))?;
    transaction.commit()?;
    Ok(Redirect::to(&format!("/works/{id}")))
}

fn set_work_cast(
    db: &Connection,
    work_id: i64,
    cast: [Option<i64>; 2],
    viewer: &str,
) -> Result<()> {
    db.execute("DELETE FROM work_personas WHERE work_id = ?1", [work_id])?;
    for persona_id in cast.into_iter().flatten() {
        personal_persona(db, persona_id, viewer)?;
        db.execute(
            "INSERT INTO work_personas (work_id, persona_id) VALUES (?1, ?2)",
            params![work_id, persona_id],
        )?;
    }
    Ok(())
}

fn owned_work(db: &Connection, id: i64, viewer: &str) -> Result<()> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM works WHERE id = ?1 AND owner = ?2)",
        params![id, viewer],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(AppError(
            StatusCode::NOT_FOUND,
            "作品が見つかりませんでした。",
        ));
    }
    Ok(())
}

async fn edit_work_cast(
    State(db): State<Db>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Html<String>> {
    let db = db.lock().unwrap();
    owned_work(&db, id, &owner(&headers))?;
    let mut query =
        db.prepare("SELECT wp.persona_id FROM work_personas wp JOIN personas p ON p.id = wp.persona_id WHERE wp.work_id = ?1 AND p.owner = ?2 ORDER BY wp.rowid")?;
    let ids = query
        .query_map(params![id, owner(&headers)], |row| row.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let cast = Cast {
        first: ids.first().map(|id| id.to_string()).unwrap_or_default(),
        second: ids.get(1).map(|id| id.to_string()).unwrap_or_default(),
    };
    let fields = cast_selects(&db, &cast, false, &owner(&headers))?;
    Ok(page(
        "登場人物を編集",
        &format!(
            "<h1>登場人物を編集</h1><form method='post'>{fields}<button class='btn'>保存する</button></form>"
        ),
    ))
}

async fn update_work_cast(
    State(db): State<Db>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Form(cast): Form<Cast>,
) -> Result<Redirect> {
    let ids = cast.ids()?;
    let transaction = &mut db.lock().unwrap();
    let transaction = transaction.transaction()?;
    owned_work(&transaction, id, &owner(&headers))?;
    set_work_cast(&transaction, id, ids, &owner(&headers))?;
    transaction.commit()?;
    Ok(Redirect::to(&format!("/works/{id}")))
}

#[derive(Deserialize)]
struct FeedQuery {
    page: Option<u32>,
}

async fn works(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(query): Query<FeedQuery>,
) -> Result<Html<String>> {
    const LIMIT: i64 = 30;
    let page_number = i64::from(query.page.unwrap_or(1).max(1));
    let db = db.lock().unwrap();
    let mut statement = db.prepare(
        "SELECT id, title, substr(body, 1, 110) FROM works WHERE owner = ?1 ORDER BY id DESC LIMIT ?2 OFFSET ?3",
    )?;
    let mut rows = statement.query(params![
        owner(&headers),
        LIMIT + 1,
        (page_number - 1) * LIMIT
    ])?;
    let mut html = String::from("<h1>自分の本棚</h1>");
    let mut count = 0;
    while count < LIMIT {
        let Some(row) = rows.next()? else { break };
        count += 1;
        let id: i64 = row.get(0)?;
        let title: String = row.get(1)?;
        let excerpt: String = row.get(2)?;
        write!(html, "<article class='feed-work'><a href='/works/{id}'><h2>{}</h2><p class='text'>{}</p></a></article>", esc(&title), esc(&excerpt)).unwrap();
    }
    if count == 0 {
        html.push_str("<p>保存した小説はまだありません。</p>");
    }
    if page_number > 1 {
        write!(
            html,
            "<a class='btn secondary' href='/works?page={}'>前のページ</a>",
            page_number - 1
        )
        .unwrap();
    }
    if rows.next()?.is_some() {
        write!(
            html,
            "<a class='btn secondary' href='/works?page={}'>次のページ</a>",
            page_number + 1
        )
        .unwrap();
    }
    Ok(layout("自分の本棚", &html, true))
}

async fn read_work(
    State(db): State<Db>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Html<String>> {
    let viewer = owner(&headers);
    let db = db.lock().unwrap();
    let (title, body): (String, String) = db
        .query_row(
            "SELECT title, body FROM works WHERE id = ?1 AND owner = ?2",
            params![id, viewer],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(AppError(
            StatusCode::NOT_FOUND,
            "作品が見つかりませんでした。",
        ))?;
    let mut cast = String::new();
    let mut query = db.prepare(
        "SELECT p.id, p.name FROM personas p JOIN work_personas w ON w.persona_id = p.id
         WHERE w.work_id = ?1 AND p.owner = ?2 ORDER BY w.rowid",
    )?;
    let mut rows = query.query(params![id, viewer])?;
    while let Some(row) = rows.next()? {
        let persona_id: i64 = row.get(0)?;
        let name: String = row.get(1)?;
        write!(cast, "<a href='/personas/{persona_id}'>{}</a> ", esc(&name)).unwrap();
    }
    if !cast.is_empty() {
        cast = format!("<p class='cast-links'>登場ペルソナ {cast}</p>");
    }
    let html = format!(
        "<a class='back' href='/works'>← 自分の本棚</a><h1>{}</h1>{cast}<article class='story text'>{}</article><a class='btn secondary' href='/works/{id}/cast'>登場人物を編集する</a><form method='post' action='/works/{id}/remove'><label class='check'><input type='checkbox' required>この小説を削除する</label><button class='btn secondary'>削除</button></form>",
        esc(&title),
        esc(&body)
    );
    Ok(page(&title, &html))
}

async fn remove_work(
    State(db): State<Db>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Redirect> {
    db.lock().unwrap().execute(
        "DELETE FROM works WHERE id = ?1 AND owner = ?2",
        params![id, owner(&headers)],
    )?;
    Ok(Redirect::to("/works"))
}

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let connection =
        Connection::open(std::env::var("PERSONA_DB").unwrap_or_else(|_| "persona.sqlite3".into()))?;
    connection.execute_batch("PRAGMA foreign_keys = ON;
        CREATE TABLE IF NOT EXISTS profiles (owner TEXT PRIMARY KEY, answers TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS personas (id INTEGER PRIMARY KEY AUTOINCREMENT, owner TEXT NOT NULL, name TEXT NOT NULL, description TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS works (id INTEGER PRIMARY KEY AUTOINCREMENT, owner TEXT NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL);")?;

    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_personas (
            work_id INTEGER NOT NULL REFERENCES works(id) ON DELETE CASCADE,
            persona_id INTEGER NOT NULL REFERENCES personas(id) ON DELETE CASCADE,
            PRIMARY KEY(work_id, persona_id)
        );
        CREATE INDEX IF NOT EXISTS work_personas_by_persona ON work_personas(persona_id, work_id);
         CREATE INDEX IF NOT EXISTS works_by_owner ON works(owner, id);
         CREATE INDEX IF NOT EXISTS personas_by_owner ON personas(owner, id);",
    )?;

    let app = Router::new()
        .route("/", get(home))
        .route(
            "/style.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/style.css")),
                )
            }),
        )
        .route("/profile", get(edit_profile).post(update_profile))
        .route("/profile/export", get(export_profile))
        .route("/story", get(story).post(story_prompt))
        .route("/story/cast", get(story_cast))
        .route("/backup", get(backup_page).post(restore_backup))
        .route("/backup/download", get(download_backup))
        .route("/personas", get(personas))
        .route("/personas/new", get(new_persona).post(save_persona))
        .route("/personas/{id}", get(persona_page))
        .route("/personas/{id}/story", get(persona_story))
        .route("/personas/{id}/remove", post(remove_persona))
        .route("/works", get(works))
        .route("/works/new", get(new_work).post(save_work))
        .route("/works/{id}", get(read_work))
        .route(
            "/works/{id}/cast",
            get(edit_work_cast).post(update_work_cast),
        )
        .route("/works/{id}/remove", post(remove_work))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(axum::middleware::from_fn(session))
        .with_state(Arc::new(Mutex::new(connection)));
    let address = std::env::var("PERSONA_BIND").unwrap_or_else(|_| "127.0.0.1:3000".into());
    let listener = tokio::net::TcpListener::bind(&address).await?;
    println!("PERSONA http://{}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}
