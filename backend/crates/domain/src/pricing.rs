use crate::money::Money;

const BASIS_POINTS: i64 = 10_000;

/// A configurable percentage between 0% and 100%, in basis points.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rate(u16);

impl Rate {
    pub const fn from_basis_points(value: u16) -> Option<Self> {
        if value <= 10_000 {
            Some(Self(value))
        } else {
            None
        }
    }

    fn points(self) -> i64 {
        i64::from(self.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaxPolicy {
    Inclusive(Rate),
    Exclusive(Rate),
}

pub struct PriceLine<'a> {
    pub variant: &'a str,
    pub unit_price: Money,
    pub quantity: u32,
}

#[derive(Clone, Copy)]
pub enum Discount {
    Fixed(Money),
    Percentage(Rate),
}

pub struct Promotion<'a> {
    pub coupon: Option<&'a str>,
    pub eligible_variants: &'a [&'a str],
    pub minimum_quantity: u32,
    pub discount: Discount,
    pub maximum_discount: Option<Money>,
}

pub struct ShippingRate<'a> {
    pub service_area: &'a str,
    pub fee: Money,
}

pub struct PricingRules<'a> {
    pub promotions: &'a [Promotion<'a>],
    pub shipping: ShippingRate<'a>,
    pub tax: TaxPolicy,
}

#[derive(Debug, Eq, PartialEq)]
pub enum PricingError {
    EmptyCart,
    InvalidQuantity,
    InvalidCoupon,
    UnsupportedDestination,
    Overflow,
}

#[derive(Debug, Eq, PartialEq)]
pub struct QuoteBreakdown {
    pub subtotal: Money,
    pub discount: Money,
    pub shipping: Money,
    pub tax: Money,
    pub tax_policy: TaxPolicy,
    pub total: Money,
}

impl PricingRules<'_> {
    /// Prices, rules, and the destination area come from verified server data.
    pub fn quote(
        &self,
        lines: &[PriceLine<'_>],
        destination_area: &str,
        coupon: Option<&str>,
    ) -> Result<QuoteBreakdown, PricingError> {
        if lines.is_empty() {
            return Err(PricingError::EmptyCart);
        }
        if self.shipping.service_area != destination_area {
            return Err(PricingError::UnsupportedDestination);
        }

        let subtotal = lines.iter().try_fold(Money::ZERO, |subtotal, line| {
            if line.quantity == 0 {
                return Err(PricingError::InvalidQuantity);
            }
            subtotal
                .checked_add(line_value(line)?)
                .ok_or(PricingError::Overflow)
        })?;
        let discount = self.discount(lines, coupon)?;
        let shipping = self.shipping.fee;
        let net = subtotal
            .checked_sub(discount)
            .and_then(|amount| amount.checked_add(shipping))
            .ok_or(PricingError::Overflow)?;

        let (tax, total) = match self.tax {
            // Apply tax after discounts and include shipping in the taxable amount.
            // Round once per quote, including when extracting already-included tax.
            TaxPolicy::Inclusive(rate) => {
                let tax = net
                    .rounded_ratio(rate.points(), BASIS_POINTS + rate.points())
                    .ok_or(PricingError::Overflow)?;
                (tax, net)
            }
            TaxPolicy::Exclusive(rate) => {
                let tax = net
                    .rounded_ratio(rate.points(), BASIS_POINTS)
                    .ok_or(PricingError::Overflow)?;
                let total = net.checked_add(tax).ok_or(PricingError::Overflow)?;
                (tax, total)
            }
        };

        Ok(QuoteBreakdown {
            subtotal,
            discount,
            shipping,
            tax,
            tax_policy: self.tax,
            total,
        })
    }

    fn discount(
        &self,
        lines: &[PriceLine<'_>],
        coupon: Option<&str>,
    ) -> Result<Money, PricingError> {
        // Apply one rule. Without a coupon, choose the largest eligible automatic discount.
        let mut best = None;
        for rule in self.promotions.iter().filter(|rule| rule.coupon == coupon) {
            if let Some(amount) = rule.eligible_discount(lines)? {
                best = Some(best.map_or(amount, |current: Money| current.max(amount)));
            }
        }

        match (coupon, best) {
            (Some(_), None) => Err(PricingError::InvalidCoupon),
            (_, amount) => Ok(amount.unwrap_or(Money::ZERO)),
        }
    }
}

impl Promotion<'_> {
    fn eligible_discount(&self, lines: &[PriceLine<'_>]) -> Result<Option<Money>, PricingError> {
        let (quantity, eligible_subtotal) = lines
            .iter()
            .filter(|line| self.eligible_variants.contains(&line.variant))
            .try_fold((0_u64, Money::ZERO), |(quantity, subtotal), line| {
                let quantity = quantity
                    .checked_add(u64::from(line.quantity))
                    .ok_or(PricingError::Overflow)?;
                let subtotal = subtotal
                    .checked_add(line_value(line)?)
                    .ok_or(PricingError::Overflow)?;
                Ok((quantity, subtotal))
            })?;

        if quantity == 0 || quantity < u64::from(self.minimum_quantity) {
            return Ok(None);
        }

        let discount = match self.discount {
            Discount::Fixed(amount) => amount,
            Discount::Percentage(rate) => eligible_subtotal
                .rounded_ratio(rate.points(), BASIS_POINTS)
                .ok_or(PricingError::Overflow)?,
        };
        let cap = self.maximum_discount.unwrap_or(eligible_subtotal);
        Ok(Some(discount.min(cap).min(eligible_subtotal)))
    }
}

fn line_value(line: &PriceLine<'_>) -> Result<Money, PricingError> {
    line.unit_price
        .checked_mul(line.quantity)
        .ok_or(PricingError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLACK_M: &str = "tee-black-m";

    fn money(amount: i64) -> Money {
        Money::from_minor(amount).unwrap()
    }

    fn rate(basis_points: u16) -> Rate {
        Rate::from_basis_points(basis_points).unwrap()
    }

    fn item(variant: &'static str, minor: i64, quantity: u32) -> PriceLine<'static> {
        PriceLine {
            variant,
            unit_price: money(minor),
            quantity,
        }
    }

    fn rules<'a>(promotions: &'a [Promotion<'a>], tax: TaxPolicy) -> PricingRules<'a> {
        PricingRules {
            promotions,
            shipping: ShippingRate {
                service_area: "bangkok",
                fee: money(3_500),
            },
            tax,
        }
    }

    fn pair_promotion() -> Promotion<'static> {
        Promotion {
            coupon: None,
            eligible_variants: &[BLACK_M],
            minimum_quantity: 2,
            discount: Discount::Fixed(money(2_000)),
            maximum_discount: None,
        }
    }

    #[test]
    fn bangkok_fixture_totals_21500_satang_with_tax_already_included() {
        let promotions = [pair_promotion()];
        let quote = rules(&promotions, TaxPolicy::Inclusive(rate(700)))
            .quote(&[item(BLACK_M, 10_000, 2)], "bangkok", None)
            .unwrap();

        assert_eq!(quote.subtotal.minor(), 20_000);
        assert_eq!(quote.discount.minor(), 2_000);
        assert_eq!(quote.shipping.minor(), 3_500);
        assert_eq!(quote.tax.minor(), 1_407);
        assert_eq!(quote.total.minor(), 21_500);
    }

    #[test]
    fn incorrect_or_ineligible_coupon_cannot_apply_a_discount() {
        let promotions = [
            pair_promotion(),
            Promotion {
                coupon: Some("PAIR"),
                ..pair_promotion()
            },
        ];
        let rules = rules(&promotions, TaxPolicy::Inclusive(rate(700)));
        assert_eq!(
            rules.quote(&[item(BLACK_M, 10_000, 2)], "bangkok", Some("WRONG")),
            Err(PricingError::InvalidCoupon)
        );
        assert_eq!(
            rules.quote(&[item(BLACK_M, 10_000, 1)], "bangkok", Some("PAIR")),
            Err(PricingError::InvalidCoupon)
        );
        let single = rules
            .quote(&[item(BLACK_M, 10_000, 1)], "bangkok", None)
            .unwrap();
        assert_eq!(single.discount, Money::ZERO);
        assert_eq!(single.total.minor(), 13_500);
    }

    #[test]
    fn discount_only_counts_eligible_variants_and_caps_one_promotion() {
        let promotions = [
            pair_promotion(),
            Promotion {
                coupon: None,
                discount: Discount::Percentage(rate(5_000)),
                maximum_discount: Some(money(3_000)),
                ..pair_promotion()
            },
            Promotion {
                coupon: Some("PAIR"),
                discount: Discount::Fixed(money(30_000)),
                ..pair_promotion()
            },
        ];
        let rules = rules(&promotions, TaxPolicy::Inclusive(rate(700)));
        let mixed = [item(BLACK_M, 10_000, 1), item("shirt-white", 10_000, 1)];
        assert_eq!(
            rules.quote(&mixed, "bangkok", None).unwrap().discount,
            Money::ZERO
        );

        let eligible = [item(BLACK_M, 10_000, 2), item("shirt-white", 5_000, 1)];
        assert_eq!(
            rules
                .quote(&eligible, "bangkok", None)
                .unwrap()
                .discount
                .minor(),
            3_000
        );
        assert_eq!(
            rules
                .quote(&eligible, "bangkok", Some("PAIR"))
                .unwrap()
                .discount
                .minor(),
            20_000
        );
    }

    #[test]
    fn exclusive_tax_rounds_half_up_once_after_discount_and_shipping() {
        let promotions = [pair_promotion()];
        let exclusive = rules(&promotions, TaxPolicy::Exclusive(rate(700)));
        let quote = exclusive
            .quote(&[item(BLACK_M, 10_000, 2)], "bangkok", None)
            .unwrap();
        assert_eq!((quote.tax.minor(), quote.total.minor()), (1_505, 23_005));

        let rounding = PricingRules {
            shipping: ShippingRate {
                service_area: "bangkok",
                fee: Money::ZERO,
            },
            ..rules(&[], TaxPolicy::Exclusive(rate(5_000)))
        };
        let quote = rounding
            .quote(&[item(BLACK_M, 1, 1)], "bangkok", None)
            .unwrap();
        assert_eq!((quote.tax.minor(), quote.total.minor()), (1, 2));
        let quote = rounding
            .quote(
                &[item(BLACK_M, 1, 1), item("shirt-white", 1, 1)],
                "bangkok",
                None,
            )
            .unwrap();
        assert_eq!((quote.tax.minor(), quote.total.minor()), (1, 3));
    }

    #[test]
    fn rejects_non_serviceable_areas_and_invalid_cart_inputs() {
        let rules = rules(&[], TaxPolicy::Inclusive(rate(700)));
        assert_eq!(
            rules.quote(&[], "bangkok", None),
            Err(PricingError::EmptyCart)
        );
        assert_eq!(
            rules.quote(&[item(BLACK_M, 100, 0)], "bangkok", None),
            Err(PricingError::InvalidQuantity)
        );
        assert_eq!(
            rules.quote(&[item(BLACK_M, 100, 1)], "unserved-area", None),
            Err(PricingError::UnsupportedDestination)
        );
        assert!(Money::from_minor(-1).is_none());
        assert!(Rate::from_basis_points(10_001).is_none());
    }

    #[test]
    fn detects_overflow_without_rejecting_a_representable_large_tax_amount() {
        let inclusive = rules(&[], TaxPolicy::Inclusive(rate(700)));
        for cart in [
            vec![item(BLACK_M, i64::MAX, 2)],
            vec![item(BLACK_M, i64::MAX, 1), item("shirt-white", 1, 1)],
            vec![item(BLACK_M, i64::MAX, 1)],
        ] {
            assert_eq!(
                inclusive.quote(&cart, "bangkok", None),
                Err(PricingError::Overflow)
            );
        }
        let almost_max = [item(BLACK_M, i64::MAX - 3_500, 1)];
        assert_eq!(
            inclusive
                .quote(&almost_max, "bangkok", None)
                .unwrap()
                .total
                .minor(),
            i64::MAX
        );
        let exclusive = rules(&[], TaxPolicy::Exclusive(rate(700)));
        assert_eq!(
            exclusive.quote(&almost_max, "bangkok", None),
            Err(PricingError::Overflow)
        );
    }
}
