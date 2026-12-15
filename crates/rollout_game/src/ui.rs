use redox_ui::game::{Localization, Node, TextEditState};

use crate::meta::{
    GOAL_COINS, GOAL_DIST, GOAL_NEAR, Profile, SKIN_PRICES, TRAIL_PRICES, UPGRADE_COSTS,
    UPGRADE_MAX,
};
use crate::sim::Sim;

pub(crate) const EN: &str = "\
title = ROLL
menu.name = Name
menu.play = Play
menu.quit = Quit
menu.best = Best: {d} m · {c} coins
menu.lang = Language: EN
menu.hint = A/D or mouse — steer · Space — jump · Esc — pause
hud.dist = Distance {d} m
hud.coins = Coins
hud.coins.one = {n} coin
hud.coins.other = {n} coins
hud.speed = {s} km/h
hud.hint = A/D steer · Space jump · Esc pause
pause.title = Paused
pause.resume = Resume
pause.menu = Main menu
over.title = Crash!
over.dist = Distance {d} m · {c} coins
over.record = New record!
over.again = Roll again
menu.shop = Shop
shop.title = Shop
shop.bank = Bank: {n} coins
shop.ball = Ball skin
shop.trail = Trail
shop.upgrades = Upgrades
shop.goals = Goals
shop.buy = Buy · {c}
shop.equip = Equip
shop.equipped = Equipped
shop.max = MAX
shop.lvl = Lv {n}
up.magnet = Magnet time
up.coin = Coin value
up.near = Near-miss bonus
up.start = Gentle start
goal.coins = Coins {a}/{b} · +{r}
goal.near = Near misses {a}/{b} · +{r}
goal.dist = Distance {a}/{b} m · +{r}
";

pub(crate) const RU: &str = "\
title = КАТИСЬ
menu.name = Имя
menu.play = Играть
menu.quit = Выход
menu.best = Рекорд: {d} м · {c} монет
menu.lang = Язык: RU
menu.hint = A/D или мышь — рулить · Пробел — прыжок · Esc — пауза
hud.dist = Дистанция {d} м
hud.coins = Монеты
hud.coins.one = {n} монета
hud.coins.few = {n} монеты
hud.coins.many = {n} монет
hud.speed = {s} км/ч
hud.hint = A/D рулить · Пробел прыжок · Esc пауза
pause.title = Пауза
pause.resume = Продолжить
pause.menu = Главное меню
over.title = Крушение!
over.dist = Дистанция {d} м · монет: {c}
over.record = Новый рекорд!
over.again = Катиться снова
menu.shop = Магазин
shop.title = Магазин
shop.bank = Банк: {n} монет
shop.ball = Скин шара
shop.trail = Шлейф
shop.upgrades = Улучшения
shop.goals = Цели
shop.buy = Купить · {c}
shop.equip = Выбрать
shop.equipped = Выбрано
shop.max = МАКС
shop.lvl = Ур. {n}
up.magnet = Время магнита
up.coin = Ценность монет
up.near = Бонус за близость
up.start = Мягкий старт
goal.coins = Монет {a}/{b} · +{r}
goal.near = Близких проходов {a}/{b} · +{r}
goal.dist = Дистанция {a}/{b} м · +{r}
";

pub(crate) fn localization() -> Localization {
    let mut loc = Localization::new("en");
    loc.add_language("en", EN).unwrap();
    loc.add_language("ru", RU).unwrap();
    loc
}


// Persistent best (temp dir, "{dist:.1} {coins}")
// ---------------------------------------------------------------------------

pub(crate) fn best_path() -> std::path::PathBuf {
    std::env::temp_dir().join("redox_demo_roll_best.txt")
}

pub(crate) fn load_best() -> Option<(f32, u32)> {
    let text = std::fs::read_to_string(best_path()).ok()?;
    let mut parts = text.split_whitespace();
    let dist: f32 = parts.next()?.parse().ok()?;
    let coins: u32 = parts.next()?.parse().ok()?;
    Some((dist, coins))
}

pub(crate) fn save_best(dist: f32, coins: u32) {
    let _ = std::fs::write(best_path(), format!("{dist:.1} {coins}"));
}

// ---------------------------------------------------------------------------
// Game UI screens
// ---------------------------------------------------------------------------

pub(crate) const NAME_FIELD: &str = "name";

pub(crate) fn panel() -> Node {
    Node::column(18.0)
        .padding(36.0)
        .background(redox_ui::game::Color(12, 16, 28, 215))
        .cross_align(redox_ui::game::Align::Center)
}

pub(crate) fn centered(content: Node) -> Node {
    Node::stack().child(content.anchored(0.5, 0.5))
}

pub(crate) fn wide(button: Node) -> Node {
    button
        .width(redox_ui::game::Dim::Fixed(420.0))
        .font_size(34.0)
}

pub(crate) fn main_menu(best: Option<(f32, u32)>, name: &TextEditState) -> Node {
    let mut column = panel().child(
        Node::label_key("title")
            .font_size(56.0)
            .color(redox_ui::game::Color(255, 210, 90, 255)),
    );
    if let Some((dist, coins)) = best {
        column = column.child(
            Node::label_key("menu.best")
                .arg("d", &format!("{dist:.0}"))
                .arg("c", &coins.to_string()),
        );
    }
    centered(
        column
            .child(Node::label_key("menu.name").font_size(24.0))
            .child(wide(Node::text_input(NAME_FIELD, name)))
            .child(Node::spacer(0.0, 6.0))
            .child(wide(Node::button_key("play", "menu.play")))
            .child(wide(Node::button_key("lang", "menu.lang")))
            .child(wide(Node::button_key("shop", "menu.shop")))
            .child(wide(Node::button_key("quit", "menu.quit")))
            .child(Node::label_key("menu.hint").font_size(20.0)),
    )
}

pub(crate) fn pause_menu() -> Node {
    centered(
        panel()
            .child(Node::label_key("pause.title").font_size(48.0))
            .child(wide(Node::button_key("resume", "pause.resume")))
            .child(wide(Node::button_key("menu", "pause.menu"))),
    )
}

pub(crate) fn over_screen(sim: &Sim, best: Option<(f32, u32)>, new_record: bool) -> Node {
    let mut column = panel()
        .child(Node::label_key("over.title").font_size(48.0))
        .child(
            Node::label_key("over.dist")
                .arg("d", &format!("{:.0}", sim.distance()))
                .arg("c", &sim.coins.to_string())
                .font_size(28.0),
        );
    if new_record {
        column = column.child(
            Node::label_key("over.record")
                .color(redox_ui::game::Color(255, 210, 90, 255))
                .font_size(28.0),
        );
    } else if let Some((dist, coins)) = best {
        column = column.child(
            Node::label_key("menu.best")
                .arg("d", &format!("{dist:.0}"))
                .arg("c", &coins.to_string()),
        );
    }
    centered(
        column
            .child(wide(Node::button_key("play", "over.again")))
            .child(wide(Node::button_key("menu", "pause.menu"))),
    )
}

pub(crate) fn hud_screen(sim: &Sim, loc: &Localization) -> Node {
    let coins = loc.plural("hud.coins", sim.coins as i64, &[]);
    Node::stack()
        .padding(8.0)
        .child(
            Node::column(8.0)
                .padding(14.0)
                .background(redox_ui::game::Color(0, 0, 0, 120))
                .child(
                    Node::label_key("hud.dist")
                        .arg("d", &format!("{:.0}", sim.distance()))
                        .font_size(30.0),
                )
                .child(Node::label(&coins).font_size(28.0))
                .child(
                    Node::label_key("hud.speed")
                        .arg("s", &format!("{:.0}", sim.speed * 3.6))
                        .font_size(24.0),
                )
                .anchored(0.0, 0.0),
        )
        .child(
            Node::label_key("hud.hint")
                .font_size(22.0)
                .anchored(0.5, 1.0),
        )
}

pub(crate) fn shop_screen(profile: &Profile, loc: &Localization) -> Node {
    let mut col = Node::column(10.0)
        .padding(28.0)
        .background(redox_ui::game::Color(12, 16, 28, 228))
        .cross_align(redox_ui::game::Align::Center)
        .child(Node::label_key("shop.title").font_size(44.0))
        .child(
            Node::label(&loc.format("shop.bank", &[("n", &profile.bank.to_string())]))
                .font_size(26.0),
        )
        .child(Node::label_key("shop.ball").font_size(24.0));
    for i in 0..SKIN_PRICES.len() {
        let text = if profile.skin as usize == i {
            loc.format("shop.equipped", &[])
        } else if profile.skins_owned & (1 << i) != 0 {
            loc.format("shop.equip", &[])
        } else {
            loc.format("shop.buy", &[("c", &SKIN_PRICES[i].to_string())])
        };
        col = col.child(Node::button(&format!("skin{i}"), &text).font_size(24.0));
    }
    col = col.child(Node::label_key("shop.trail").font_size(24.0));
    for i in 0..TRAIL_PRICES.len() {
        let text = if profile.trail as usize == i {
            loc.format("shop.equipped", &[])
        } else if profile.trails_owned & (1 << i) != 0 {
            loc.format("shop.equip", &[])
        } else {
            loc.format("shop.buy", &[("c", &TRAIL_PRICES[i].to_string())])
        };
        col = col.child(Node::button(&format!("trail{i}"), &text).font_size(24.0));
    }
    col = col.child(Node::label_key("shop.upgrades").font_size(24.0));
    let up_names = ["up.magnet", "up.coin", "up.near", "up.start"];
    for i in 0..UPGRADE_MAX.len() {
        let lvl = profile.upgrades[i];
        let max = UPGRADE_MAX[i];
        let lvl_text = loc.format("shop.lvl", &[("n", &lvl.to_string())]);
        col = col.child(
            Node::label(&format!(
                "{} {lvl_text} / {max}",
                loc.format(up_names[i], &[])
            ))
            .font_size(20.0),
        );
        let text = if lvl >= max {
            loc.format("shop.max", &[])
        } else {
            loc.format(
                "shop.buy",
                &[("c", &UPGRADE_COSTS[i][lvl as usize].to_string())],
            )
        };
        col = col.child(Node::button(&format!("up{i}"), &text).font_size(24.0));
    }
    col = col.child(Node::label_key("shop.goals").font_size(24.0));
    let goal_lines = [
        ("goal.coins", profile.lifetime_coins, GOAL_COINS, 0u16),
        ("goal.near", profile.lifetime_near, GOAL_NEAR, 3u16),
        ("goal.dist", profile.lifetime_dist, GOAL_DIST, 6u16),
    ];
    for (key, cur, tiers, base_bit) in goal_lines {
        for (k, &(threshold, reward)) in tiers.iter().enumerate() {
            if profile.goals_claimed & (1 << (base_bit + k as u16)) == 0 {
                col = col.child(
                    Node::label(&loc.format(
                        key,
                        &[
                            ("a", &cur.min(threshold).to_string()),
                            ("b", &threshold.to_string()),
                            ("r", &reward.to_string()),
                        ],
                    ))
                    .font_size(18.0),
                );
            }
        }
    }
    col = col.child(wide(Node::button_key("menu", "pause.menu")).font_size(26.0));
    centered(col)
}

// ---------------------------------------------------------------------------
