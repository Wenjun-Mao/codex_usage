//! Static, script-free styles shared with the existing desktop and web clients.
pub const CSS: &str = concat!(
    include_str!("../styles/base.css"),
    include_str!("../styles/metrics.css"),
    include_str!("../styles/models.css"),
    include_str!("../styles/views.css"),
    include_str!("../styles/comparison.css"),
    include_str!("../styles/temporal.css"),
    include_str!("../styles/economics.css"),
    include_str!("../styles/allowance.css"),
    include_str!("../styles/images.css"),
    include_str!("../styles/speed.css"),
    include_str!("../styles/chart.css"),
    include_str!("../styles/axis.css"),
    include_str!("../styles/overview.css"),
);
