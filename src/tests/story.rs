use super::harvest::teleport;
use super::*;
use crate::story::world;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

/// A one-NPC disk named `play` installed in a scratch directory.
fn install_disk() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ishtaria-story-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("play");
    write(&root, "datadisk.yaml", "id: play\nversion: 1.0.0\nname: Test\nrequires_ruleset: \"1\"\nlicense: CC0-1.0\nattribution: Test\nlanguages: [en, cs]\ncover: media/cover/art.jpg\n");
    let strings = "place.hut: Hut\nnpc.hermit: Hermit\nhi: Hi\nbye: Bye\nq: Quest\nq.s1: One\nq.s2: Two\nmusic.t: Tune\nr: Walk\nr.a: Go\nr.b: Arrived\nk.t: Hermits\nk.x: Hermits live alone.\nk.c: A painting, public domain.\n";
    write(&root, "i18n/en.yaml", strings);
    write(&root, "i18n/cs.yaml", strings);
    write(
        &root,
        "places/p.yaml",
        "- {id: hut, kind: building, name_key: place.hut, spawn: true, music: t, music_radius_m: 50}\n",
    );
    write(&root, "npcs/n.yaml", "- {id: hermit, name_key: npc.hermit, place: hut, character: {pack: retro, skin: humanMaleA}, dialogue: hermit, about: hermit, portrait: media/portraits/hermit.jpg}\n");
    write(&root, "knowledge.yaml", "- {id: hermit, title_key: k.t, text_key: k.x, image: media/knowledge/hermit.jpg, credit_key: k.c, wikipedia: {en: Hermit, cs: Poustevník}}\n");
    write(
        &root,
        "music/m.yaml",
        "- {id: t, file: media/music/t.ogg, title_key: music.t, loop: true}\n",
    );
    write(&root, "quests/q.yaml", "id: q\ntitle_key: q\nstart_stage: s1\nstart_place: hut\nstages:\n  s1: {text_key: q.s1}\n  s2: {text_key: q.s2, final: true}\n");
    write(&root, "quests/p.yaml", "id: p\ntitle_key: q\nstart_stage: a\nstart_place: hut\nstages:\n  a: {text_key: q.s1}\n  b: {text_key: q.s1}\n  c: {text_key: q.s2, final: true}\n");
    write(&root, "quests/r.yaml", "id: r\ntitle_key: r\nstart_stage: a\nstages:\n  a: {text_key: r.a, reach: {place: hut, radius_m: 30, goto: b}}\n  b: {text_key: r.b, final: true}\n");
    write(&root, "dialogues/hermit.yaml", "id: hermit\nmusic: t\nstart: hi\nnodes:\n  hi:\n    text_key: hi\n    choices:\n      - {text_key: bye, if: {gold_at_least: 5}, effects: [{gold: -5}, {once: {key: reward, effects: [{gold: 20}, {set_stage: {quest: q, stage: s2}}]}}, {set_flag: met}, {set_stage: {quest: r, stage: a}}]}\n");
    fs::create_dir_all(root.join("media/portraits")).unwrap();
    fs::create_dir_all(root.join("media/knowledge")).unwrap();
    fs::write(
        root.join("media/knowledge/hermit.jpg"),
        b"\xff\xd8not a picture",
    )
    .unwrap();
    fs::create_dir_all(root.join("media/music")).unwrap();
    fs::create_dir_all(root.join("media/cover")).unwrap();
    fs::write(
        root.join("media/cover/art.jpg"),
        b"\xff\xd8not a jpeg either",
    )
    .unwrap();
    fs::write(
        root.join("media/portraits/hermit.jpg"),
        b"\xff\xd8not really a jpeg",
    )
    .unwrap();
    fs::write(root.join("media/music/t.ogg"), b"OggS not really audio").unwrap();
    fs::create_dir_all(root.join("media/voice/cs")).unwrap();
    fs::write(root.join("media/voice/cs/hi.ogg"), b"OggS spoken").unwrap();
    dir
}

async fn apply_disk(pool: &PgPool, world_id: i64) {
    // The admin tool records only id and version; the server pins the content hash.
    sqlx::query("INSERT INTO world_datadisks (world_id, disk_id, version, position) VALUES ($1, 'play', '1.0.0', 0)")
        .bind(world_id)
        .execute(pool)
        .await
        .unwrap();
}

async fn post(router: &Router, token: &str, path: &str, body: serde_json::Value) -> Response {
    player_request(router, "POST", path, &body.to_string(), token).await
}

#[sqlx::test]
#[ignore = "requires DATABASE_URL pointing to PostgreSQL with CREATEDB permission"]
async fn dialogue_is_server_authoritative_replay_safe_and_range_checked(pool: PgPool) {
    let _auth_test = AUTH_TESTS.acquire().await.unwrap();
    let dir = install_disk();
    std::env::set_var("ISHTARIA_DATADISK_DIR", &dir);
    world::reset_cache().await;
    let world_id = initialize_spawn_world(&pool).await;
    let state = AppState {
        pool: pool.clone(),
        world_id,
    };
    let router = app(state.clone());
    let token = create_session(&router, "visitor").await;
    let player_id: i64 = sqlx::query_scalar("SELECT id FROM players")
        .fetch_one(&pool)
        .await
        .unwrap();

    // Without an applied disk the world has no story.
    let response = post(
        &router,
        &token,
        "/story/dialogue/start",
        serde_json::json!({"npc_id": "play:hermit"}),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    apply_disk(&pool, world_id).await;
    world::reset_cache().await;

    let story = world::world(&state).await.unwrap().expect("disk applied");
    let pinned: Option<String> = sqlx::query_scalar("SELECT sha256 FROM world_datadisks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(pinned.as_deref(), Some(story.story.disks[0].2.as_str()));
    let npc = story.npcs[0].clone();
    assert_eq!(npc.id, "play:hermit");
    assert_eq!(story.areas.len(), 1, "the place with music is an area");
    assert_eq!(story.areas[0].radius_m, 50.0);
    assert_eq!(
        story.areas[0].music.url,
        "/story/media/play/media/music/t.ogg"
    );
    assert_eq!(
        npc.portrait.as_deref(),
        Some("/story/media/play/media/portraits/hermit.jpg")
    );
    let anchors: i64 = sqlx::query_scalar("SELECT count(*) FROM story_anchors")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(anchors, 1, "the place is persisted");

    // The disk's spawn place is where new characters appear; characters that already stood
    // somewhere stay where they are.
    let before: [f64; 3] = {
        let (x, y, z): (f64, f64, f64) =
            sqlx::query_as("SELECT position_x, position_y, position_z FROM players WHERE id = $1")
                .bind(player_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        [x, y, z]
    };
    let newcomer = create_session(&router, "newcomer").await;
    let _ = newcomer;
    let (x, y, z): (f64, f64, f64) = sqlx::query_as(
        "SELECT position_x, position_y, position_z FROM players WHERE username = 'newcomer'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let apart =
        |a: [f64; 3], b: [f64; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt();
    assert!(
        apart([x, y, z], npc.position) < 25.0,
        "the newcomer woke up by the place of the disk"
    );
    assert!(
        apart([x, y, z], before) > 1000.0,
        "not at the ordinary spawn"
    );
    let still: (f64, f64, f64) =
        sqlx::query_as("SELECT position_x, position_y, position_z FROM players WHERE id = $1")
            .bind(player_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        [still.0, still.1, still.2],
        before,
        "an existing character does not move"
    );

    // Placement is persisted: a rebuilt world finds the same NPC position.
    world::reset_cache().await;
    assert_eq!(world::world(&state).await.unwrap().unwrap().npcs[0], npc);

    // Too far to talk.
    let far = [npc.position[0] + 50.0, npc.position[1], npc.position[2]];
    teleport(&pool, player_id, far).await;
    let response = post(
        &router,
        &token,
        "/story/dialogue/start",
        serde_json::json!({"npc_id": "play:hermit"}),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response =
        player_request(&router, "GET", "/story/npcs/play:hermit/about", "", &token).await;
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "too far to listen"
    );

    teleport(&pool, player_id, npc.position).await;
    let response = post(
        &router,
        &token,
        "/story/dialogue/start",
        serde_json::json!({"npc_id": "play:hermit", "lang": "cs"}),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let started = response_json(response).await;
    assert_eq!(started["node"]["text_key"], "play:hi");
    assert_eq!(
        started["node"]["voice"], "/story/media/play/media/voice/cs/hi.ogg",
        "the spoken line comes in the requested language"
    );
    assert_eq!(
        started["music"]["url"],
        "/story/media/play/media/music/t.ogg"
    );
    assert_eq!(started["music"]["loop"], true);
    assert_eq!(started["about"], true, "the character has a card to tell");
    // The node the conversation opened with is remembered for the character, once.
    let visits: Vec<String> = sqlx::query_scalar(
        "SELECT dialogue_id || '#' || node_id FROM player_dialogue_visits WHERE player_id = $1",
    )
    .bind(player_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(visits, ["play:hermit#hi"]);
    assert_eq!(started["node"]["choices"][0]["seen"], false);
    let response =
        player_request(&router, "GET", "/story/npcs/play:hermit/about", "", &token).await;
    assert_eq!(response.status(), StatusCode::OK);
    let card = response_json(response).await;
    assert_eq!(card["text_key"], "play:k.x");
    assert_eq!(card["credit_key"], "play:k.c");
    assert_eq!(
        card["image"],
        "/story/media/play/media/knowledge/hermit.jpg"
    );
    assert_eq!(card["wikipedia"]["cs"], "Poustevník");
    assert_eq!(card["wikipedia"]["en"], "Hermit");
    let response =
        player_request(&router, "GET", "/story/npcs/play:nobody/about", "", &token).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let seq = started["seq"].as_i64().unwrap();
    let gold_before = gold_of(&pool, player_id).await;

    // Unknown choice and stale sequence change nothing.
    let bad = post(
        &router,
        &token,
        "/story/dialogue/choose",
        serde_json::json!({"npc_id": "play:hermit", "seq": seq, "choice": 7}),
    )
    .await;
    assert_eq!(bad.status(), StatusCode::CONFLICT);
    let stale = post(
        &router,
        &token,
        "/story/dialogue/choose",
        serde_json::json!({"npc_id": "play:hermit", "seq": seq + 5, "choice": 0}),
    )
    .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(gold_of(&pool, player_id).await, gold_before);

    // The same answer sent twice at once is applied exactly once.
    let body = serde_json::json!({"npc_id": "play:hermit", "seq": seq, "choice": 0});
    let (first, second) = tokio::join!(
        post(&router, &token, "/story/dialogue/choose", body.clone()),
        post(&router, &token, "/story/dialogue/choose", body.clone())
    );
    let mut codes = [first.status(), second.status()];
    codes.sort();
    assert_eq!(codes, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_eq!(gold_of(&pool, player_id).await, gold_before - 5 + 20);

    // Replaying the old answer is refused; a new conversation pays 5 but the reward is once.
    let replay = post(&router, &token, "/story/dialogue/choose", body).await;
    assert_eq!(replay.status(), StatusCode::CONFLICT);
    let again = response_json(
        post(
            &router,
            &token,
            "/story/dialogue/start",
            serde_json::json!({"npc_id": "play:hermit"}),
        )
        .await,
    )
    .await;
    let reply = post(
        &router,
        &token,
        "/story/dialogue/choose",
        serde_json::json!({"npc_id": "play:hermit", "seq": again["seq"], "choice": 0}),
    )
    .await;
    assert_eq!(reply.status(), StatusCode::OK);
    assert_eq!(response_json(reply).await["open"], false);
    assert_eq!(gold_of(&pool, player_id).await, gold_before + 15 - 5);

    // Quest log and flags are server state.
    let quests =
        response_json(player_request(&router, "GET", "/story/quests", "", &token).await).await;
    let first = quests
        .as_array()
        .unwrap()
        .iter()
        .find(|quest| quest["quest"] == "play:q")
        .unwrap();
    assert_eq!(first["stage"], "s2");
    assert_eq!(first["final"], true);

    // A quest that asks the player to reach a place advances only once they are there.
    sqlx::query("UPDATE player_quests SET stage = 'a' WHERE quest_id = 'play:r'")
        .execute(&pool)
        .await
        .unwrap();
    teleport(&pool, player_id, far).await;
    let away =
        response_json(player_request(&router, "GET", "/story/quests", "", &token).await).await;
    let walk = |list: &serde_json::Value| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|q| q["quest"] == "play:r")
            .map(|q| q["stage"].clone())
    };
    assert_eq!(walk(&away), Some(serde_json::json!("a")));
    teleport(&pool, player_id, npc.position).await;
    let there =
        response_json(player_request(&router, "GET", "/story/quests", "", &token).await).await;
    assert_eq!(walk(&there), Some(serde_json::json!("b")));

    // Poor players cannot pay: the choice is not even offered.
    set_gold(&pool, Some(player_id), 3).await;
    let poor = response_json(
        post(
            &router,
            &token,
            "/story/dialogue/start",
            serde_json::json!({"npc_id": "play:hermit"}),
        )
        .await,
    )
    .await;
    assert_eq!(poor["node"]["choices"], serde_json::json!([]));
    assert_eq!(gold_of(&pool, player_id).await, 3);

    // Translations and media.
    let strings = request(&router, "/story/strings").await;
    assert_eq!(strings.status(), StatusCode::OK);
    let tag = strings.headers()[header::ETAG].to_str().unwrap().to_owned();
    let json = response_json(strings).await;
    assert_eq!(json["languages"]["cs"]["play:hi"], "Hi");
    let cached = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/story/strings")
                .header(header::IF_NONE_MATCH, tag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);

    // The world announces its datadisks and where their covers can be fetched without signing in.
    let announced = request(&router, "/world").await;
    assert_eq!(announced.status(), StatusCode::OK);
    let announced: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(announced.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        announced["datadisks"],
        serde_json::json!([{"id": "play", "version": "1.0.0", "name": "Test", "cover": "/story/media/play/media/cover/art.jpg", "player_character": null, "player_model": null, "player_body": null}])
    );
    let cover = request(&router, "/story/media/play/media/cover/art.jpg").await;
    assert_eq!(cover.status(), StatusCode::OK);
    assert_eq!(cover.headers()[header::CONTENT_TYPE], "image/jpeg");

    let image = request(&router, "/story/media/play/media/portraits/hermit.jpg").await;
    assert_eq!(image.status(), StatusCode::OK);
    assert_eq!(image.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(
        request(&router, "/story/media/play/media/music/t.ogg")
            .await
            .headers()[header::CONTENT_TYPE],
        "audio/ogg"
    );
    for path in [
        "/story/media/play/datadisk.yaml",
        "/story/media/play/media/portraits/missing.jpg",
        "/story/media/play/media/../datadisk.yaml",
        "/story/media/other/media/portraits/hermit.jpg",
        "/story/media/play/%2e%2e/datadisk.yaml",
    ] {
        let code = request(&router, path).await.status();
        assert!(
            code == StatusCode::NOT_FOUND || code == StatusCode::BAD_REQUEST,
            "{path} gave {code}"
        );
    }

    // A disk that changed after world generation is refused instead of silently used.
    write(&dir.join("play"), "i18n/en.yaml", "tampered: yes\n");
    world::reset_cache().await;
    assert_eq!(
        request(&router, "/story/strings").await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );

    std::env::remove_var("ISHTARIA_DATADISK_DIR");
    world::reset_cache().await;
    let _ = fs::remove_dir_all(dir);
}

/// A conversation keeps a walking character standing (migration 0040): the stop is renewed by every answer, ended by leaving, and
/// the time it lasted is added to what the character has stood when the next conversation begins.
#[sqlx::test]
#[ignore = "requires DATABASE_URL pointing to PostgreSQL with CREATEDB permission"]
async fn a_conversation_keeps_a_character_standing_and_the_time_it_stood_adds_up(pool: PgPool) {
    let world_id = initialize_spawn_world(&pool).await;
    let keep = world::KEEP_STANDING_MS;
    let stop = || async {
        sqlx::query_as::<_, (i64, i64, i64)>(
            "SELECT shift_ms, pause_from_ms, pause_to_ms FROM npc_pauses WHERE world_id = $1 AND npc_id = 'play:walker'",
        )
        .bind(world_id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    world::keep_standing(&pool, world_id, "play:walker", 1_000)
        .await
        .unwrap();
    assert_eq!(
        stop().await,
        (0, 1_000, 1_000 + keep),
        "the first answer begins a stop"
    );
    world::keep_standing(&pool, world_id, "play:walker", 61_000)
        .await
        .unwrap();
    assert_eq!(
        stop().await,
        (0, 1_000, 61_000 + keep),
        "the next answer renews the same stop"
    );
    world::let_walk(&pool, world_id, "play:walker", 100_000)
        .await
        .unwrap();
    assert_eq!(stop().await, (0, 1_000, 100_000), "leaving ends it at once");
    world::keep_standing(&pool, world_id, "play:walker", 200_000)
        .await
        .unwrap();
    assert_eq!(
        stop().await,
        (99_000, 200_000, 200_000 + keep),
        "a new conversation adds the stop that is over to the time stood"
    );
    world::let_walk(&pool, world_id, "play:walker", 150_000)
        .await
        .unwrap();
    let (_, from, to) = stop().await;
    assert!(to >= from, "a stop never ends before it began");
}

/// A disk `read` whose place carries a readable tablet that grants the disk's hidden achievement.
fn install_reading_disk() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ishtaria-story-read-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("read");
    write(&root, "datadisk.yaml", "id: read\nversion: 1.0.0\nname: Test\nrequires_ruleset: \"1\"\nlicense: CC0-1.0\nattribution: Test\nlanguages: [en]\n");
    write(&root, "i18n/en.yaml", "place.shrine: Shrine\nk.t: Tablet\nk.x: For the goddess.\nk.c: Our own render.\na.t: Reader\na.d: Read the tablet.\n");
    write(&root, "places/p.yaml", "- {id: shrine, kind: building, name_key: place.shrine, spawn: true, structure: {model: media/models/architecture/box.glb, about: tablet, achievement: reader}}\n");
    write(&root, "knowledge.yaml", "- {id: tablet, title_key: k.t, text_key: k.x, image: media/knowledge/tablet.jpg, credit_key: k.c, wikipedia: {en: Foundation_deposit}}\n");
    write(&root, "achievements.yaml", "- {id: reader, title_key: a.t, description_key: a.d, icon: foundation_tablet, hidden: true}\n");
    fs::create_dir_all(root.join("media/knowledge")).unwrap();
    fs::write(
        root.join("media/knowledge/tablet.jpg"),
        b"\xff\xd8not a picture",
    )
    .unwrap();
    fs::create_dir_all(root.join("media/models/architecture")).unwrap();
    fs::write(
        root.join("media/models/architecture/box.glb"),
        crate::glb::tests::sample(5125),
    )
    .unwrap();
    dir
}

#[sqlx::test]
#[ignore = "requires DATABASE_URL pointing to PostgreSQL with CREATEDB permission"]
async fn reading_a_tablet_earns_the_disks_hidden_achievement_once(pool: PgPool) {
    let _auth_test = AUTH_TESTS.acquire().await.unwrap();
    let dir = install_reading_disk();
    std::env::set_var("ISHTARIA_DATADISK_DIR", &dir);
    world::reset_cache().await;
    let world_id = initialize_spawn_world(&pool).await;
    let state = AppState {
        pool: pool.clone(),
        world_id,
    };
    let router = app(state.clone());
    let token = create_session(&router, "reader").await;
    let player_id: i64 = sqlx::query_scalar("SELECT id FROM players")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO world_datadisks (world_id, disk_id, version, position) VALUES ($1, 'read', '1.0.0', 0)")
        .bind(world_id)
        .execute(&pool)
        .await
        .unwrap();
    world::reset_cache().await;
    let story = world::world(&state).await.unwrap().expect("disk applied");
    let tablet = story
        .props
        .iter()
        .find(|prop| prop.id == "read:shrine")
        .expect("the structure is built");
    assert!(tablet.readable, "clients learn that it can be read");
    let at = tablet.position;

    // The disk's achievement follows the engine's, hidden and named for Steam.
    let response = player_request(&router, "GET", "/achievements", "", &token).await;
    let catalog = response_json(response).await;
    let entries = catalog["achievements"].as_array().unwrap();
    assert_eq!(entries[0]["steam"], "FIRST_HARVEST");
    let entry = entries.last().unwrap();
    assert_eq!(entry["id"], "read:reader");
    assert_eq!(entry["steam"], "READ__READER");
    assert_eq!(entry["story"], true);
    assert_eq!(entry["category"], "story");
    assert_eq!(entry["title"], "", "a hidden achievement keeps its secret");

    let read = |router: Router, token: String| async move {
        player_request(
            &router,
            "POST",
            "/story/places/read:shrine/read",
            "",
            &token,
        )
        .await
    };
    teleport(&pool, player_id, [at[0] + 40.0, at[1], at[2]]).await;
    let response = read(router.clone(), token.clone()).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN, "too far to read");
    let response = player_request(
        &router,
        "POST",
        "/story/places/read:nowhere/read",
        "",
        &token,
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let earned: i64 = sqlx::query_scalar("SELECT count(*) FROM player_achievements")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(earned, 0, "nothing is earned from afar");

    teleport(&pool, player_id, at).await;
    for _ in 0..2 {
        let response = read(router.clone(), token.clone()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let card = response_json(response).await;
        assert_eq!(card["text_key"], "read:k.x");
        assert_eq!(
            card["image"],
            "/story/media/read/media/knowledge/tablet.jpg"
        );
        assert_eq!(card["wikipedia"]["en"], "Foundation_deposit");
    }
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT subject FROM player_events WHERE recipient_id = $1 AND kind = 'achievement'",
    )
    .bind(player_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        events,
        ["read:reader"],
        "announced once, however often it is read"
    );

    let response = player_request(&router, "GET", "/players/me/achievements", "", &token).await;
    let mine = response_json(response).await;
    assert_eq!(mine["earned"][0]["id"], "read:reader");
    let shown = mine["achievements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "read:reader")
        .unwrap();
    assert_eq!(
        shown["title"], "read:a.t",
        "earned: the disk's key is shown"
    );
    assert_eq!(shown["description"], "read:a.d");

    // The cached story would otherwise follow the next test into its world.
    std::env::remove_var("ISHTARIA_DATADISK_DIR");
    world::reset_cache().await;
    let _ = fs::remove_dir_all(dir);
}

/// Puts the player's health at 1 and hurts them by 1 (a fall); whether they died for good.
async fn die_once(state: &AppState, player_id: i64) -> bool {
    sqlx::query("UPDATE players SET health = 1, health_fraction = 0 WHERE id = $1")
        .bind(player_id)
        .execute(&state.pool)
        .await
        .unwrap();
    let mut transaction = state.pool.begin().await.unwrap();
    let died = crate::survival::hurt(
        state,
        &mut transaction,
        player_id,
        1,
        crate::survival::DamageCause::Fall,
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    died
}

async fn inventory(pool: &PgPool, player_id: i64) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT item_id, quantity FROM player_inventory WHERE player_id = $1 ORDER BY item_id",
    )
    .bind(player_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn set_item(pool: &PgPool, player_id: i64, item: &str, quantity: i64) {
    sqlx::query("INSERT INTO player_inventory (player_id, item_id, quantity) VALUES ($1, $2, $3) ON CONFLICT (player_id, item_id) DO UPDATE SET quantity = EXCLUDED.quantity")
        .bind(player_id)
        .bind(item)
        .bind(quantity)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test]
#[ignore = "requires DATABASE_URL pointing to PostgreSQL with CREATEDB permission"]
async fn a_story_death_returns_to_where_the_quest_last_changed(pool: PgPool) {
    let _auth_test = AUTH_TESTS.acquire().await.unwrap();
    let dir = install_disk();
    std::env::set_var("ISHTARIA_DATADISK_DIR", &dir);
    let world_id = initialize_spawn_world(&pool).await;
    apply_disk(&pool, world_id).await;
    world::reset_cache().await;
    let state = AppState {
        pool: pool.clone(),
        world_id,
    };
    let router = app(state.clone());
    let _token = create_session(&router, "hunter").await;
    let (player_id, x, y, z): (i64, f64, f64, f64) =
        sqlx::query_as("SELECT id, position_x, position_y, position_z FROM players")
            .fetch_one(&pool)
            .await
            .unwrap();
    let reached = [x, y, z];
    // The quest has moved past its first stage here: the trigger keeps this spot and the inventory.
    sqlx::query(
        "INSERT INTO player_quests (player_id, quest_id, stage) VALUES ($1, 'play:p', 'b')",
    )
    .bind(player_id)
    .execute(&pool)
    .await
    .unwrap();
    let carried = inventory(&pool, player_id).await;
    let (apple, apples) = carried
        .iter()
        .find(|(item, _)| item == "apple")
        .cloned()
        .expect("a starter apple");
    // Since then: found gold and stones, ate an apple.
    let gold = carried
        .iter()
        .find(|(item, _)| item == "gold")
        .map_or(0, |(_, quantity)| *quantity);
    set_item(&pool, player_id, "gold", gold + 40).await;
    set_item(&pool, player_id, "stone", 5).await;
    set_item(&pool, player_id, &apple, apples - 1).await;
    let length = (x * x + y * y + z * z).sqrt();
    let away = [x + 150.0, y, z]
        .map(|value| value * length / ((x + 150.0).powi(2) + y * y + z * z).sqrt());
    teleport(&pool, player_id, away).await;
    assert!(
        !die_once(&state, player_id).await,
        "past the first stage a story death restarts the quest instead of a memorial"
    );
    let (stage, health, died, px, py, pz): (String, i32, bool, f64, f64, f64) = sqlx::query_as(
        "SELECT q.stage, p.health, p.died_at IS NOT NULL, p.position_x, p.position_y, p.position_z
         FROM players p JOIN player_quests q ON q.player_id = p.id WHERE p.id = $1",
    )
    .bind(player_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stage, "b", "the stage is kept");
    assert_eq!(health, 100);
    assert!(!died);
    assert_eq!([px, py, pz], reached, "back where the stage was reached");
    let mut expected = carried.clone();
    for entry in &mut expected {
        if entry.0 == apple {
            entry.1 = apples - 1;
        }
    }
    assert_eq!(
        inventory(&pool, player_id).await,
        expected,
        "what was gained since the checkpoint is gone, what was used stays used"
    );
    let graves: i64 = sqlx::query_scalar("SELECT count(*) FROM graves")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(graves, 0);

    // A quest row from before the checkpoints falls back to the quest's start place and keeps the inventory.
    sqlx::query("UPDATE player_quests SET checkpoint_x = NULL, checkpoint_y = NULL, checkpoint_z = NULL, checkpoint_at = NULL")
        .execute(&pool)
        .await
        .unwrap();
    set_item(&pool, player_id, "stone", 2).await;
    teleport(&pool, player_id, away).await;
    assert!(!die_once(&state, player_id).await);
    let story = world::world(&state).await.unwrap().expect("disk applied");
    let start = story.story.quests["play:p"].start_place.clone().unwrap();
    let hut = world::site_position(&story.sites[&start]);
    let back: (f64, f64, f64) =
        sqlx::query_as("SELECT position_x, position_y, position_z FROM players WHERE id = $1")
            .bind(player_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!([back.0, back.1, back.2], hut);
    assert!(inventory(&pool, player_id)
        .await
        .contains(&("stone".to_owned(), 2)));

    // Back on the first stage the death is the engine's: a memorial that keeps the inventory.
    sqlx::query("UPDATE player_quests SET stage = 'a'")
        .execute(&pool)
        .await
        .unwrap();
    let before = inventory(&pool, player_id).await;
    assert!(
        die_once(&state, player_id).await,
        "a death on the first stage is permanent"
    );
    let kept: Vec<(String, i64)> =
        sqlx::query_as("SELECT item_id, quantity FROM grave_inventory ORDER BY item_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(kept, before, "the memorial keeps the inventory");

    std::env::remove_var("ISHTARIA_DATADISK_DIR");
    world::reset_cache().await;
    let _ = fs::remove_dir_all(dir);
}

fn install_sky_disk() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ishtaria-story-sky-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("sky");
    write(&root, "datadisk.yaml", "id: sky\nversion: 1.0.0\nname: Test\nrequires_ruleset: \"1\"\nlicense: CC0-1.0\nattribution: Test\nlanguages: [en]\n");
    write(&root, "i18n/en.yaml", "place.hut: Hut\nplace.tent: Tent\nnpc.hermit: Hermit\nhi: Hi\nlights: Lights\nask: Ask\nbye: Bye\na.t: Disc\na.d: Saw it.\n");
    write(&root, "places/p.yaml", "- {id: hut, kind: building, name_key: place.hut, spawn: true}\n- {id: tent, kind: building, name_key: place.tent}\n");
    write(&root, "npcs/n.yaml", "- {id: hermit, name_key: npc.hermit, place: hut, character: {pack: retro, skin: humanMaleA}, dialogue: hermit}\n");
    write(&root, "dialogues/hermit.yaml", "id: hermit\nstart: hi\nnodes:\n  hi:\n    text_key: hi\n    choices:\n      - {text_key: ask, goto: lights}\n  lights:\n    text_key: lights\n    effects: [{sky_ship: disc}]\n    choices:\n      - {text_key: bye}\n");
    write(
        &root,
        "achievements.yaml",
        "- {id: saw_disc, title_key: a.t, description_key: a.d, icon: foundation_tablet}\n",
    );
    write(&root, "sky_flyers.yaml", "interval_s: 3600\nduration_s: 90\naltitude_m: 2500\ncities: [hut, tent]\nships:\n  - {id: disc, model: media/models/disc.glb, scale: 4, achievement: saw_disc}\n");
    fs::create_dir_all(root.join("media/models")).unwrap();
    fs::write(
        root.join("media/models/disc.glb"),
        crate::glb::tests::sample(5125),
    )
    .unwrap();
    dir
}

#[sqlx::test]
#[ignore = "requires DATABASE_URL pointing to PostgreSQL with CREATEDB permission"]
async fn being_told_of_a_sky_ship_sends_one_over_the_player_and_earns_its_achievement_once(
    pool: PgPool,
) {
    let _auth_test = AUTH_TESTS.acquire().await.unwrap();
    let dir = install_sky_disk();
    std::env::set_var("ISHTARIA_DATADISK_DIR", &dir);
    world::reset_cache().await;
    let world_id = initialize_spawn_world(&pool).await;
    let state = AppState {
        pool: pool.clone(),
        world_id,
    };
    let router = app(state.clone());
    let token = create_session(&router, "watcher").await;
    let player_id: i64 = sqlx::query_scalar("SELECT id FROM players")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO world_datadisks (world_id, disk_id, version, position) VALUES ($1, 'sky', '1.0.0', 0)")
        .bind(world_id)
        .execute(&pool)
        .await
        .unwrap();
    world::reset_cache().await;
    let story = world::world(&state).await.unwrap().expect("disk applied");
    let npc = story.npcs[0].clone();

    // The schedule is public and names the kinds of ship and the flights of this hour.
    let response = player_request(&router, "GET", "/story/sky_flights", "", &token).await;
    assert_eq!(response.status(), StatusCode::OK);
    let sky = response_json(response).await;
    assert_eq!(sky["ships"][0]["id"], "disc");
    assert_eq!(sky["ships"][0]["model"], "sky/media/models/disc.glb");
    assert!(
        !sky["flights"].as_array().unwrap().is_empty(),
        "a flight of this or the next hour"
    );

    teleport(&pool, player_id, npc.position).await;
    let talk = || async {
        let started = response_json(
            post(
                &router,
                &token,
                "/story/dialogue/start",
                serde_json::json!({"npc_id": "sky:hermit"}),
            )
            .await,
        )
        .await;
        let seq = started["seq"].as_i64().unwrap();
        let response = post(
            &router,
            &token,
            "/story/dialogue/choose",
            serde_json::json!({"npc_id": "sky:hermit", "seq": seq, "choice": 0}),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
    };
    let events = || async {
        response_json(player_request(&router, "GET", "/events?after=0", "", &token).await).await
            ["events"]
            .as_array()
            .unwrap()
            .clone()
    };

    talk().await;
    let seen = events().await;
    let flyovers: Vec<_> = seen.iter().filter(|e| e["kind"] == "sky_flyover").collect();
    assert_eq!(flyovers.len(), 1, "one ship flies over");
    assert_eq!(flyovers[0]["subject"], "disc");
    assert!(
        seen.iter()
            .any(|e| e["kind"] == "achievement" && e["subject"] == "sky:saw_disc"),
        "the achievement is announced"
    );

    // Told again, the ship flies again, but the achievement is earned only once.
    talk().await;
    let seen = events().await;
    assert_eq!(
        seen.iter().filter(|e| e["kind"] == "sky_flyover").count(),
        2
    );
    assert_eq!(
        seen.iter()
            .filter(|e| e["kind"] == "achievement" && e["subject"] == "sky:saw_disc")
            .count(),
        1
    );
    let earned: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM player_achievements WHERE achievement = 'sky:saw_disc'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(earned, 1);
}
