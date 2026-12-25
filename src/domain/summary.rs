use super::{Account, AccountId, Direction, Engine, Error, Money, Position};

#[derive(Clone, Debug, PartialEq)]
pub struct PositionSummary {
    pub symbol: String,
    pub qty: i64,
    pub cost: Money,
    /// What the position could be closed for, with built-up bond interest. For futures and
    /// currencies this is the size of the position, not money that the account has.
    pub market_value: Money,
    pub margin: Money,
    pub unrealized: Money,
    pub realized: Money,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountSummary {
    pub account: Account,
    /// Money set aside for open orders.
    pub reserved: Money,
    /// Money set aside for positions on margin.
    pub margin: Money,
    /// What can still be spent.
    pub buying_power: Money,
    /// What the account would be worth if everything were closed now.
    pub equity: Money,
    pub realized: Money,
    pub unrealized: Money,
    /// Interest received less interest paid, with what has built up so far.
    pub interest: Money,
    pub borrowed: Money,
    pub lent: Money,
    pub positions: Vec<PositionSummary>,
}

impl Engine {
    pub fn summary(&self, id: AccountId) -> Result<AccountSummary, Error> {
        let account = self.account(id)?;
        let buying_power = self.funds(account, None, None);
        let mut summary = AccountSummary {
            reserved: self.funds_without_orders(account) - buying_power,
            margin: Money::ZERO,
            buying_power,
            equity: account.cash,
            realized: Money::ZERO,
            unrealized: Money::ZERO,
            interest: account.interest,
            borrowed: Money::ZERO,
            lent: Money::ZERO,
            account: account.clone(),
            positions: Vec::new(),
        };
        for (symbol, position) in &account.positions {
            let Position { qty, cost, realized } = *position;
            summary.realized += realized;
            let Some(terms) = self.terms(symbol) else {
                continue;
            };
            let (market_value, unrealized) = (terms.market_value(qty), terms.unrealized(position));
            let margin = terms.margin(qty);
            summary.unrealized += unrealized;
            summary.margin += margin;
            summary.interest += terms.instrument.accrued(self.date).times(qty);
            summary.equity +=
                if terms.instrument.is_margined() { unrealized } else { market_value };
            summary.positions.push(PositionSummary {
                symbol: symbol.clone(),
                qty,
                cost,
                market_value,
                margin,
                unrealized,
                realized,
            });
        }
        let relief = self.hedge_relief(account, None, None);
        summary.margin = (summary.margin - relief.margin).max(Money::ZERO);
        for repo in self.repos(id) {
            let interest = repo.interest(self.date);
            summary.equity += repo.value(self.date);
            match repo.direction {
                Direction::Borrow => {
                    summary.borrowed += repo.cash;
                    summary.interest -= interest;
                }
                Direction::Lend => {
                    summary.lent += repo.cash;
                    summary.interest += interest;
                }
            }
        }
        Ok(summary)
    }

    pub(super) fn funds_without_orders(&self, account: &Account) -> Money {
        let effects = account
            .positions
            .iter()
            .filter_map(|(symbol, position)| Some(self.terms(symbol)?.effect(position)));
        account.cash + effects.sum() + self.hedge_relief(account, None, None).funds
    }
}
