use usage_query::Totals;

// Keep unavailable values distinct from measured zero even when a group
// combines unpriced models, excluded review traffic and known amounts.
#[derive(Clone, Copy, Default)]
pub struct Coverage {
    priced: bool,
    missing: bool,
    excluded: bool,
}

impl Coverage {
    pub fn of(t: &Totals, unit: &str) -> Self {
        let (gap, excluded) = match unit {
            "tokens" => (0, 0),
            "credits" => (t.unknown_credits, 0),
            _ => (t.unknown_usd, t.excluded),
        };
        Self {
            priced: t.total() > gap + excluded,
            missing: gap > 0,
            excluded: excluded > 0,
        }
    }
    pub fn merge(&mut self, other: Self) {
        self.priced |= other.priced;
        self.missing |= other.missing;
        self.excluded |= other.excluded;
    }
    pub fn incomplete(self) -> bool {
        self.missing || self.excluded
    }
    pub fn unavailable(self) -> bool {
        self.incomplete() && !self.priced
    }
    pub fn label(self, mut amount: String) -> String {
        if self.unavailable() {
            return if self.missing {
                "Unpriced"
            } else {
                "API-excluded"
            }
            .into();
        }
        if self.incomplete() {
            amount += " known";
        }
        amount
    }
}
