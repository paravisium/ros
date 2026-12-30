//! Arrondis de flottants (absents de `core` sans bibliothèque standard).

pub trait Arrondi {
    fn round(self) -> f32;
    fn floor(self) -> f32;
}

impl Arrondi for f32 {
    fn round(self) -> f32 {
        if self >= 0.0 { (self + 0.5) as i64 as f32 } else { -((-self + 0.5) as i64 as f32) }
    }
    fn floor(self) -> f32 {
        let t = self as i64 as f32;
        if t > self { t - 1.0 } else { t }
    }
}
