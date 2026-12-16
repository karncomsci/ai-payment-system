/// A nonnegative Thai baht amount stored in satang.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Money(i64);

impl Money {
    pub const ZERO: Self = Self(0);
    pub const CURRENCY: &str = "THB";

    pub const fn from_minor(minor: i64) -> Option<Self> {
        if minor >= 0 { Some(Self(minor)) } else { None }
    }

    pub const fn minor(self) -> i64 {
        self.0
    }

    pub fn checked_add(self, other: Self) -> Option<Self> {
        self.0.checked_add(other.0).map(Self)
    }

    pub fn checked_sub(self, other: Self) -> Option<Self> {
        Self::from_minor(self.0.checked_sub(other.0)?)
    }

    pub fn checked_mul(self, quantity: u32) -> Option<Self> {
        self.0.checked_mul(i64::from(quantity)).map(Self)
    }

    /// Round a nonnegative fraction of this amount half up to a satang.
    /// Split the integer and fractional parts before multiplying so valid large
    /// percentages do not overflow merely because of their intermediate product.
    pub(crate) fn rounded_ratio(self, numerator: i64, denominator: i64) -> Option<Self> {
        let whole = self.0.checked_div(denominator)?.checked_mul(numerator)?;
        let fractional = self.0.checked_rem(denominator)?.checked_mul(numerator)?;
        let rounded = fractional
            .checked_add(denominator / 2)?
            .checked_div(denominator)?;
        Self::from_minor(whole.checked_add(rounded)?)
    }
}
