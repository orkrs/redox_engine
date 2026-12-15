//! Game UI: localization (RU/EN), main menu, how-to, HUD (compartment
//! status, crew, inventory, objective, prompt) and station panels.

use redox_ui::game::{Localization, Node};

use crate::meta::MetaProfile;
use crate::sim::*;

pub(crate) const EN: &str = "\
title = MARATRAUMA
menu.play = Dive
menu.how = How to play
menu.quit = Quit
menu.lang = Language: EN
menu.best = Marks {m} · Best {d} m · Runs {r}
menu.hint = WASD move · mouse look · E interact · LMB fire · Tab switch crew
how.title = How to play
how.1 = Take the helm on the bridge (E opens the panel): throttle up to depart.
how.2 = Watch the grid: reactor, batteries, pumps and oxygen generation all draw power.
how.3 = Breach? Seal doors, patch the hole (hold E), restore power, pump dry.
how.4 = Fire: isolate the compartment and hold E to extinguish.
how.5 = Order bots by switching bodies (Tab) — everyone can do every job, roles just help.
how.6 = EVA from the airlock (bow, E): mine crystals, watch your tank, come back.
hud.hint = WASD · mouse · E hold = work · Tab = switch crew · Esc pause
pause.title = Paused
pause.resume = Resume
pause.menu = Main menu
over.title = The abyss kept the crew
win.title = Home dock reached
over.stats = Distance {d} m · Kills {k} · Marks +{m}
over.again = Dive again
comp.0 = Reactor room
comp.1 = Engine room
comp.2 = Cargo hold
comp.3 = Medbay
comp.4 = Bridge
comp.5 = Airlock / turret
role.captain = Captain
role.engineer = Engineer
role.mechanic = Mechanic
role.medic = Medic
role.security = Security
dev.reactor = Reactor
dev.battery = Battery bank
dev.engine = Engine
dev.oxygen = Oxygen generator
dev.pump = Pumps
dev.fabricator = Fabricator
dev.medstation = Med station
dev.helm = Helm & sonar
dev.turret = Turret scope
rec.o2tank = O2 tank
rec.bandage = Bandages x2
rec.ammo = Ammo x30
rec.fuelrod = Fuel rod
rec.weldfuel = Welding fuel x2
rec.medkit = Medkit
obj.prep = Depart: take the helm and throttle up
obj.cargo = Deliver the cargo crate to the forward dock
obj.mining = EVA from the airlock: mine 3 crystal samples
obj.nest = Clear the guardian creatures outside the hull
obj.final = Deep run: reach the home dock
obj.done = Voyage complete
hud.depth = Depth {d} m
hud.speed = Speed {s} m/s
hud.power = Grid {p}%
hud.hull = Hull {h}%
hud.route = Route {d} m
hud.hp = HP {h}
hud.o2 = O2 {v}
hud.tank = Tank {v}s
hud.ammo = Ammo {n}
hud.blood = BLEEDING
hud.drown = NO AIR
st.close = Close [E]
st.throttle = Reactor {v}%
st.auto_on = Auto throttle: ON
st.auto_off = Auto throttle: OFF
st.rod = Install fuel rod
st.helmthr = Helm {v}%
st.trim = Trim {v}
st.sonar = Sonar ping
st.decon = Deconstruct ammo -10
st.treatself = Treat self
st.crafting = Crafting...
st.turretinfo = Turret: {s}
st.manned = manned
st.unmanned = unmanned
pr.breach = Hold E: patch breach
pr.fire = Hold E: extinguish
pr.repair = Hold E: repair
pr.treat = Hold E: treat
pr.mine = Hold E: mine crystal
pr.station = E: station panel
pr.door = E: door
pr.airlock = E: airlock (EVA)
pr.airlock_in = E: enter submarine
inv.scrap = scrap
inv.copper = copper
inv.minerals = minerals
inv.bandages = bandages
inv.ammo = ammo
inv.fuelrods = rods
inv.o2tanks = O2 tanks
inv.weldfuel = weld fuel
inv.medkits = medkits
inv.cargo = cargo
";

pub(crate) const RU: &str = "\
title = МАРАТРАУМА
menu.play = Погрузиться
menu.how = Как играть
menu.quit = Выход
menu.lang = Язык: RU
menu.best = Метки {m} · Рекорд {d} м · Рейсов {r}
menu.hint = WASD движение · мышь осмотр · E действие · ЛКМ огонь · Tab смена crew
how.title = Как играть
how.1 = Встань к штурвалу на мостике (E открывает панель): дай ход, чтобы отчалить.
how.2 = Следи за сетью: реактор, батареи, насосы и кислород едят один бюджет мощности.
how.3 = Пробоина? Закрой двери, завари дыру (удерживай E), верни ток и откачай воду.
how.4 = Пожар: изолируй отсек и удерживай E, чтобы потушить.
how.5 = Отдавай приказы сменой тела (Tab): любую работу может делать каждый, роли лишь помогают.
how.6 = Выход в открытый космос через шлюз (нос, E): добудь кристаллы, следи за баллоном, возвращайся.
hud.hint = WASD · мышь · E удерживать = работа · Tab = смена crew · Esc пауза
pause.title = Пауза
pause.resume = Продолжить
pause.menu = Главное меню
over.title = Бездна забрала экипаж
win.title = Домашний док достигнут
over.stats = Дистанция {d} м · Убийств {k} · Меток +{m}
over.again = Погрузиться снова
comp.0 = Реакторная
comp.1 = Машинное отделение
comp.2 = Грузовой отсек
comp.3 = Медблок
comp.4 = Мостик
comp.5 = Шлюз и турель
role.captain = Капитан
role.engineer = Инженер
role.mechanic = Механик
role.medic = Медик
role.security = Охрана
dev.reactor = Реактор
dev.battery = Батарейный блок
dev.engine = Двигатель
dev.oxygen = Генератор кислорода
dev.pump = Насосы
dev.fabricator = Фабрикатор
dev.medstation = Медстанция
dev.helm = Штурвал и сонар
dev.turret = Перископ турели
rec.o2tank = Баллон O2
rec.bandage = Перевязки x2
rec.ammo = Боеприпасы x30
rec.fuelrod = Топливный стержень
rec.weldfuel = Сварочное топливо x2
rec.medkit = Медкомплект
obj.prep = Отчаливай: встань к штурвалу и дай ход
obj.cargo = Доставь ящик с грузом на передовой док
obj.mining = Выход в скафандре: добудь 3 образца кристаллов
obj.nest = Зачисть стражей снаружи корпуса
obj.final = Глубокий переход: дойди до домашнего дока
obj.done = Рейс завершён
hud.depth = Глубина {d} м
hud.speed = Скорость {s} м/с
hud.power = Сеть {p}%
hud.hull = Корпус {h}%
hud.route = Маршрут {d} м
hud.hp = HP {h}
hud.o2 = O2 {v}
hud.tank = Баллон {v}с
hud.ammo = Боеприпасы {n}
hud.blood = КРОВОТЕЧЕНИЕ
hud.drown = НЕТ ВОЗДУХА
st.close = Закрыть [E]
st.throttle = Реактор {v}%
st.auto_on = Автогаз: ВКЛ
st.auto_off = Автогаз: ВЫКЛ
st.rod = Установить стержень
st.helmthr = Ход {v}%
st.trim = Трим {v}
st.sonar = Сонар-пинг
st.decon = Разобрать боеприпасы -10
st.treatself = Лечить себя
st.crafting = Изготовление...
st.turretinfo = Турель: {s}
st.manned = занята
st.unmanned = свободна
pr.breach = Удерживай E: заварить пробоину
pr.fire = Удерживай E: потушить
pr.repair = Удерживай E: починить
pr.treat = Удерживай E: лечить
pr.mine = Удерживай E: добыть кристалл
pr.station = E: панель станции
pr.door = E: дверь
pr.airlock = E: шлюз (EVA)
pr.airlock_in = E: войти в подлодку
inv.scrap = металлолом
inv.copper = медь
inv.minerals = минералы
inv.bandages = перевязки
inv.ammo = боеприпасы
inv.fuelrods = стержни
inv.o2tanks = баллоны O2
inv.weldfuel = свар. топливо
inv.medkits = медкомплекты
inv.cargo = груз
";

pub(crate) fn localization() -> Localization {
    let mut loc = Localization::new("en");
    loc.add_language("en", EN).unwrap();
    loc.add_language("ru", RU).unwrap();
    loc
}

pub(crate) fn panel() -> Node {
    Node::column(14.0)
        .padding(32.0)
        .background(redox_ui::game::Color(10, 15, 26, 220))
        .cross_align(redox_ui::game::Align::Center)
}

pub(crate) fn centered(content: Node) -> Node {
    Node::stack().child(content.anchored(0.5, 0.5))
}

pub(crate) fn wide(button: Node) -> Node {
    button
        .width(redox_ui::game::Dim::Fixed(420.0))
        .font_size(32.0)
}

pub(crate) fn main_menu(meta: &MetaProfile) -> Node {
    centered(
        panel()
            .child(
                Node::label_key("title")
                    .font_size(60.0)
                    .color(redox_ui::game::Color(120, 220, 230, 255)),
            )
            .child(
                Node::label_key("menu.best")
                    .arg("m", &meta.marks.to_string())
                    .arg("d", &meta.best_dist.to_string())
                    .arg("r", &meta.runs.to_string())
                    .font_size(22.0),
            )
            .child(Node::spacer(0.0, 8.0))
            .child(wide(Node::button_key("play", "menu.play")))
            .child(wide(Node::button_key("how", "menu.how")))
            .child(wide(Node::button_key("lang", "menu.lang")))
            .child(wide(Node::button_key("quit", "menu.quit")))
            .child(Node::label_key("menu.hint").font_size(19.0)),
    )
}

pub(crate) fn how_screen() -> Node {
    let mut col = panel()
        .child(Node::label_key("how.title").font_size(44.0))
        .child(Node::spacer(0.0, 6.0));
    for i in 1..=6 {
        col = col.child(Node::label_key(&format!("how.{i}")).font_size(21.0));
    }
    centered(col.child(wide(Node::button_key("menu", "pause.menu"))))
}

pub(crate) fn pause_menu() -> Node {
    centered(
        panel()
            .child(Node::label_key("pause.title").font_size(48.0))
            .child(wide(Node::button_key("resume", "pause.resume")))
            .child(wide(Node::button_key("menu", "pause.menu"))),
    )
}

pub(crate) fn over_screen(sim: &Sim, won: bool) -> Node {
    centered(
        panel()
            .child(Node::label_key(if won { "win.title" } else { "over.title" }).font_size(46.0))
            .child(
                Node::label_key("over.stats")
                    .arg("d", &format!("{:.0}", sim.time * sim.speed.max(1.0)))
                    .arg("k", &sim.kills.to_string())
                    .arg("m", &sim.run_marks.to_string())
                    .font_size(24.0),
            )
            .child(wide(Node::button_key("play", "over.again")))
            .child(wide(Node::button_key("menu", "pause.menu"))),
    )
}

fn comp_status_line(sim: &Sim, loc: &Localization, comp: usize) -> String {
    let c = &sim.compartments[comp];
    let fire = if c.fire > 0.05 { " FIRE" } else { "" };
    format!(
        "{}: H2O {:.0}% · O2 {:.0}%{}",
        loc.format(&format!("comp.{comp}"), &[]),
        c.water * 100.0,
        c.oxygen * 100.0,
        fire
    )
}

fn station_panel(sim: &Sim, loc: &Localization, kind: DeviceKind) -> Node {
    let mut col = Node::column(8.0)
        .padding(20.0)
        .background(redox_ui::game::Color(10, 15, 26, 228))
        .child(Node::label_key(kind.name_key()).font_size(26.0));
    let btn = |id: &str, text: String| Node::button(id, &text).font_size(22.0);
    match kind {
        DeviceKind::Reactor => {
            col = col
                .child(Node::label(&loc.format(
                    "st.throttle",
                    &[("v", &format!("{:.0}", sim.reactor_throttle * 100.0))],
                )).font_size(20.0))
                .child(btn("reactor-", "−".to_string()))
                .child(btn("reactor+", "+".to_string()))
                .child(btn(
                    "reactor_auto",
                    loc.format(if sim.reactor_auto { "st.auto_on" } else { "st.auto_off" }, &[]),
                ))
                .child(btn("rod", loc.format("st.rod", &[])));
        }
        DeviceKind::Helm => {
            col = col
                .child(Node::label(&loc.format(
                    "st.helmthr",
                    &[("v", &format!("{:.0}", sim.helm_throttle * 100.0))],
                )).font_size(20.0))
                .child(btn("helm-", "−".to_string()))
                .child(btn("helm+", "+".to_string()))
                .child(Node::label(&loc.format(
                    "st.trim",
                    &[("v", &format!("{:.1}", sim.ballast_trim))],
                )).font_size(20.0))
                .child(btn("trim-", "−".to_string()))
                .child(btn("trim+", "+".to_string()))
                .child(btn("sonar", loc.format("st.sonar", &[])));
        }
        DeviceKind::Fabricator => {
            if sim.craft.is_some() {
                col = col.child(Node::label_key("st.crafting").font_size(20.0));
            }
            for (i, r) in RECIPES.iter().enumerate() {
                let mut cost = String::new();
                if r.scrap > 0 {
                    cost.push_str(&format!(" {}×{}", loc.format("inv.scrap", &[]), r.scrap));
                }
                if r.copper > 0 {
                    cost.push_str(&format!(" {}×{}", loc.format("inv.copper", &[]), r.copper));
                }
                if r.minerals > 0 {
                    cost.push_str(&format!(" {}×{}", loc.format("inv.minerals", &[]), r.minerals));
                }
                if r.bandages > 0 {
                    cost.push_str(&format!(" {}×{}", loc.format("inv.bandages", &[]), r.bandages));
                }
                col = col.child(btn(
                    &format!("craft{i}"),
                    format!("{} ·{}", loc.format(r.name_key, &[]), cost),
                ));
            }
            col = col.child(btn("decon", loc.format("st.decon", &[])));
        }
        DeviceKind::MedStation => {
            col = col.child(btn("treat_self", loc.format("st.treatself", &[])));
        }
        DeviceKind::Turret => {
            col = col.child(Node::label(&loc.format(
                "st.turretinfo",
                &[(
                    "s",
                    &loc.format(if sim.turret_manned() { "st.manned" } else { "st.unmanned" }, &[]),
                )],
            )).font_size(20.0));
        }
        _ => {}
    }
    col = col.child(btn("panel_close", loc.format("st.close", &[])));
    col
}

pub(crate) fn hud_screen(
    sim: &Sim,
    loc: &Localization,
    prompt: &str,
    panel: Option<DeviceKind>,
) -> Node {
    let player = &sim.crew[sim.player_id];
    let objective_key = match sim.mission.leg {
        Leg::Prep => "obj.prep",
        Leg::CargoRun => "obj.cargo",
        Leg::Mining => "obj.mining",
        Leg::Nest => "obj.nest",
        Leg::FinalRun => "obj.final",
        Leg::Done => "obj.done",
    };
    let mut left = Node::column(4.0)
        .padding(12.0)
        .background(redox_ui::game::Color(0, 0, 0, 130))
        .child(Node::label_key(objective_key).font_size(20.0))
        .child(Node::label(&loc.format("hud.depth", &[("d", &format!("{:.0}", sim.depth))])).font_size(19.0))
        .child(Node::label(&loc.format("hud.speed", &[("s", &format!("{:.1}", sim.speed))])).font_size(19.0))
        .child(Node::label(&loc.format("hud.power", &[("p", &format!("{:.0}", sim.brownout * 100.0))])).font_size(19.0))
        .child(Node::label(&loc.format("hud.hull", &[("h", &format!("{:.0}", sim.hull * 100.0))])).font_size(19.0));
    if matches!(sim.mission.leg, Leg::CargoRun | Leg::FinalRun) {
        left = left.child(Node::label(&loc.format(
            "hud.route",
            &[("d", &format!("{:.0}", sim.mission.route_remaining.max(0.0)))],
        )).font_size(19.0));
    }
    for comp in 0..COMP_COUNT {
        left = left.child(Node::label(&comp_status_line(sim, loc, comp)).font_size(16.0));
    }

    let mut crew_col = Node::column(4.0)
        .padding(12.0)
        .background(redox_ui::game::Color(0, 0, 0, 130));
    for (i, c) in sim.crew.iter().enumerate() {
        let marker = if i == sim.player_id { "▶ " } else { "" };
        let status = if !c.alive {
            "✝"
        } else if c.bleeding {
            "!"
        } else if c.outside {
            "EVA"
        } else {
            ""
        };
        crew_col = crew_col.child(
            Node::label(&format!(
                "{marker}{} {} {:.0} {status}",
                c.name,
                loc.format(c.role.name_key(), &[]),
                c.hp,
            ))
            .font_size(17.0),
        );
    }

    let inv = format!(
        "{} {} · {} {} · {} {} · {} {} · {} {}",
        loc.format("inv.scrap", &[]),
        sim.stores.scrap,
        loc.format("inv.copper", &[]),
        sim.stores.copper,
        loc.format("inv.minerals", &[]),
        sim.stores.minerals,
        loc.format("hud.ammo", &[("n", &sim.stores.ammo.to_string())]),
        "",
        loc.format("inv.bandages", &[]),
        sim.stores.bandages,
    );

    let status_line = if player.bleeding {
        loc.format("hud.blood", &[])
    } else if player.o2_meter < 35.0 {
        loc.format("hud.drown", &[])
    } else if player.outside {
        loc.format("hud.tank", &[("v", &format!("{:.0}", player.tank))])
    } else if player.o2_meter < 70.0 {
        loc.format("hud.o2", &[("v", &format!("{:.0}", player.o2_meter))])
    } else {
        loc.format("hud.hp", &[("h", &format!("{:.0}", player.hp))])
    };

    let mut root = Node::stack()
        .padding(8.0)
        .child(left.anchored(0.0, 0.0))
        .child(crew_col.anchored(1.0, 0.0))
        .child(
            Node::column(2.0)
                .child(Node::label(&inv).font_size(17.0))
                .child(Node::label(&status_line).font_size(20.0))
                .anchored(0.0, 1.0),
        )
        .child(Node::label_key("hud.hint").font_size(17.0).anchored(1.0, 1.0));
    if !prompt.is_empty() {
        root = root.child(Node::label(prompt).font_size(24.0).anchored(0.5, 1.0));
    }
    if let Some(kind) = panel {
        root = root.child(station_panel(sim, loc, kind).anchored(1.0, 0.5));
    }
    root
}
