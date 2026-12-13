//! Source identity is independent of a tab's caption and of a chart's viewport.

/// A reconnect keeps the session but invalidates callbacks from the previous epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub session_id: u64,
    pub epoch: u64,
}

/// One decoded field. A route is concrete (e.g. an actual topic, not a filter).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LiveSource {
    pub session: SessionKey,
    pub endpoint: String,
    pub route: String,
    pub binding_id: u64,
    pub revision: u64,
    pub channel: String,
}

/// A chart accepts decoded fields or dataset columns, never terminal bytes.
/// Offset, visibility and request generation belong to the consuming view.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PlotSource {
    Live(LiveSource),
    Csv {
        dataset_id: u64,
        schema_revision: u64,
        column: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn same_field_isolated_by_route_epoch_binding_and_dataset() {
        let a = LiveSource {
            session: SessionKey {
                session_id: 3,
                epoch: 1,
            },
            endpoint: "broker".into(),
            route: "lab/a/data".into(),
            binding_id: 7,
            revision: 1,
            channel: "temp".into(),
        };
        let csv = |schema_revision| PlotSource::Csv {
            dataset_id: 1,
            schema_revision,
            column: "temp".into(),
        };
        let sources = [
            PlotSource::Live(a.clone()),
            PlotSource::Live(LiveSource {
                route: "lab/b/data".into(),
                ..a.clone()
            }),
            PlotSource::Live(LiveSource {
                revision: 2,
                ..a.clone()
            }),
            PlotSource::Live(LiveSource {
                session: SessionKey {
                    epoch: 2,
                    ..a.session
                },
                ..a
            }),
            csv(1),
            csv(2),
        ];
        assert_eq!(sources.iter().collect::<HashSet<_>>().len(), sources.len());
    }
}
