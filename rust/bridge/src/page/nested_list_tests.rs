use super::stage::Stage;
use loom_runtime::session::Input;

fn settle(stage: &mut Stage) {
    for _ in 0..12 {
        let time = stage.time + 0.25;
        stage.draw(time, &[]);
    }
}

#[test]
fn a_lazy_list_of_nested_loops_scrolls_back_to_an_earlier_group() {
    let rows: Vec<Input> = (0..60).map(Input::Int).collect();
    let fields: Vec<_> = (0..3).map(|id| [("id", Input::Int(id)), ("rows", Input::List(&rows))]).collect();
    let groups: Vec<_> = fields.iter().map(|fields| Input::Record(fields)).collect();
    let mut stage = Stage::open(r#"state groups = []
        ScrollView {
            LazyVStack(spacing: 0) {
                for group in groups key group.id {
                    Image("h\(group.id)").fillWidth().frame(height: 12)
                    for row in group.rows key row { Image("p\(group.id).\(row)").fillWidth().frame(height: 30) }
                }
            }
        }.fillWidth().fillHeight().id("s")"#);
    stage.size = [200., 120.];
    stage.draw(0., &[("groups", Input::List(&groups))]);
    settle(&mut stage);
    for target in [3000., 100., 3000., 700., 2000., 50.] {
        stage.scroll("s", target);
        settle(&mut stage);
        assert_eq!(stage.offset("s"), target);
    }
}
