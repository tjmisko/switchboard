//! Pane titles. Titles are sampled on each refresh.

use super::Map;
use crate::model::location::Location;
use std::{collections::HashMap, io};

pub struct PaneTitle {
    pub pane: String,
    pub title: String,
}

pub struct PaneSample {
    pub sampled_at: i64,
    pub ok: bool,
    pub titles: HashMap<Location, PaneTitle>,
}

impl PaneSample {
    pub fn empty() -> PaneSample {
        PaneSample {
            sampled_at: 0,
            ok: false,
            titles: HashMap::new(),
        }
    }

    pub(super) fn from_refresh(sampled_at: i64, refreshed: &io::Result<Map>) -> PaneSample {
        let Ok(map) = refreshed else {
            return PaneSample {
                sampled_at,
                ok: false,
                titles: HashMap::new(),
            };
        };
        let titles = map
            .routes
            .iter()
            .map(|(location, route)| {
                let pane = route.pane();
                let title = PaneTitle {
                    pane: format!("{:?}", pane.handle),
                    title: pane.title.clone(),
                };
                (*location, title)
            })
            .collect();
        PaneSample {
            sampled_at,
            ok: true,
            titles,
        }
    }
}
