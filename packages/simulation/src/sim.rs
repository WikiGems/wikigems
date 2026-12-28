use std::collections::VecDeque;

use rand::{RngExt, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};

use crate::catalog::{Rarity, BOT_HANDLES, CATALOG};
use crate::chain::{ChainBackend, CLAIM_PRICE_USDC_MINOR};

const INITIAL_PLAYER_USDC: u64 = 25_000_000; // $25.00
const INITIAL_PLAYERS: usize = 5;
const MAX_EVENTS: usize = 80;
const MAX_HISTORY: usize = 60;

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct PlayerStats {
    pub packs_opened: u32,
    pub trades: u32,
    pub buys: u32,
    pub sales: u32,
    pub mints: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct PlayerState {
    pub id: String,
    pub handle: String,
    pub color: String,
    pub wallet_pubkey: String,
    pub usdc_minor: u64,
    pub sleeping: bool,
    pub sleep_ticks: u64,
    pub controlled_by_human: bool,
    pub free_claims_remaining: u32,
    pub stats: PlayerStats,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct BidInfo {
    pub bidder_id: String,
    pub bidder_handle: String,
    pub amount_minor: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
pub enum CardStatus {
    Offchain,
    Minting,
    Minted,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct CardState {
    pub gem_id: u64,
    pub article_id: String,
    pub title: String,
    pub category: String,
    pub rarity: Rarity,
    pub attack: u32,
    pub defense: u32,
    pub estimated_value_minor: u64,
    pub owner_id: String,
    pub status: CardStatus,
    pub mint_address: Option<String>,
    pub listed_price_minor: Option<u64>,
    pub for_trade: bool,
    pub locked: bool,
    pub best_bid: Option<BidInfo>,
    pub notice_active: bool,
    pub notice_ticks: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct TradeOffer {
    pub id: u64,
    pub proposer_id: String,
    pub counterparty_id: String,
    pub offered_gem_id: u64,
    pub requested_gem_id: u64,
    pub created_tick: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct PendingTxView {
    pub id: u64,
    pub kind: String,
    pub actor_id: String,
    pub target_id: Option<String>,
    pub gem_id: u64,
    pub amount_minor: Option<u64>,
    pub queued_tick: u64,
    pub summary: String,
}

#[derive(Debug, Clone)]
enum PendingOpKind {
    Mint {
        owner_id: String,
        gem_id: u64,
        paid: bool,
    },
    BuyOffchain {
        buyer_id: String,
        seller_id: String,
        gem_id: u64,
        price_minor: u64,
    },
    BuyOnchain {
        buyer_id: String,
        seller_id: String,
        gem_id: u64,
        price_minor: u64,
    },
    ListOnchain {
        seller_id: String,
        gem_id: u64,
        price_minor: u64,
    },
    PlaceBid {
        bidder_id: String,
        gem_id: u64,
        amount_minor: u64,
    },
    AcceptBid {
        seller_id: String,
        bidder_id: String,
        gem_id: u64,
        amount_minor: u64,
    },
}

#[derive(Debug, Clone)]
struct PendingOp {
    id: u64,
    queued_tick: u64,
    summary: String,
    kind: PendingOpKind,
}

impl PendingOp {
    fn to_view(&self) -> PendingTxView {
        match &self.kind {
            PendingOpKind::Mint {
                owner_id,
                gem_id,
                paid,
            } => PendingTxView {
                id: self.id,
                kind: "mint".into(),
                actor_id: owner_id.clone(),
                target_id: None,
                gem_id: *gem_id,
                amount_minor: if *paid {
                    Some(CLAIM_PRICE_USDC_MINOR)
                } else {
                    Some(0)
                },
                queued_tick: self.queued_tick,
                summary: self.summary.clone(),
            },
            PendingOpKind::BuyOffchain {
                buyer_id,
                seller_id,
                gem_id,
                price_minor,
            }
            | PendingOpKind::BuyOnchain {
                buyer_id,
                seller_id,
                gem_id,
                price_minor,
            } => PendingTxView {
                id: self.id,
                kind: "buy".into(),
                actor_id: buyer_id.clone(),
                target_id: Some(seller_id.clone()),
                gem_id: *gem_id,
                amount_minor: Some(*price_minor),
                queued_tick: self.queued_tick,
                summary: self.summary.clone(),
            },
            PendingOpKind::ListOnchain {
                seller_id,
                gem_id,
                price_minor,
            } => PendingTxView {
                id: self.id,
                kind: "list".into(),
                actor_id: seller_id.clone(),
                target_id: None,
                gem_id: *gem_id,
                amount_minor: Some(*price_minor),
                queued_tick: self.queued_tick,
                summary: self.summary.clone(),
            },
            PendingOpKind::PlaceBid {
                bidder_id,
                gem_id,
                amount_minor,
            } => PendingTxView {
                id: self.id,
                kind: "bid".into(),
                actor_id: bidder_id.clone(),
                target_id: None,
                gem_id: *gem_id,
                amount_minor: Some(*amount_minor),
                queued_tick: self.queued_tick,
                summary: self.summary.clone(),
            },
            PendingOpKind::AcceptBid {
                seller_id,
                bidder_id,
                gem_id,
                amount_minor,
            } => PendingTxView {
                id: self.id,
                kind: "accept_bid".into(),
                actor_id: seller_id.clone(),
                target_id: Some(bidder_id.clone()),
                gem_id: *gem_id,
                amount_minor: Some(*amount_minor),
                queued_tick: self.queued_tick,
                summary: self.summary.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct SimEvent {
    pub id: u64,
    pub tick: u64,
    pub kind: String,
    pub status: String,
    pub from_player_id: Option<String>,
    pub to_player_id: Option<String>,
    pub gem_ids: Vec<u64>,
    pub amount_minor: Option<u64>,
    pub tx_signature: Option<String>,
    pub via_server: bool,
    pub via_chain: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ValuePoint {
    pub tick: u64,
    pub market_cap_minor: u64,
    pub volume_minor: u64,
    pub avg_card_minor: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct MarketMetrics {
    pub total_market_cap_minor: u64,
    pub total_volume_minor: u64,
    pub treasury_usdc_minor: u64,
    pub sponsor_sol_lamports: u64,
    pub minted_count: usize,
    pub offchain_count: usize,
    pub active_listings_count: usize,
    pub active_bids_count: usize,
    pub pending_tx_count: usize,
    pub completed_trades_count: u64,
    pub slot: u64,
    pub tx_count: u64,
    pub chain_halted: bool,
    pub program_id: String,
    pub usdc_mint: String,
    pub value_history: Vec<ValuePoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct WorldSnapshot {
    pub seed: u64,
    pub tick: u64,
    pub paused: bool,
    pub speed: f64,
    pub players: Vec<PlayerState>,
    pub cards: Vec<CardState>,
    pub trade_offers: Vec<TradeOffer>,
    pub pending_txs: Vec<PendingTxView>,
    pub recent_events: Vec<SimEvent>,
    pub metrics: MarketMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct TickBroadcast {
    pub snapshot: WorldSnapshot,
    pub new_events: Vec<SimEvent>,
}

#[derive(Debug, Clone, Deserialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlayerAction {
    OpenPack,
    Mint {
        gem_id: u64,
    },
    List {
        gem_id: u64,
        price_minor: Option<u64>,
    },
    Buy {
        gem_id: u64,
    },
    Trade {
        offered_gem_id: u64,
        requested_gem_id: u64,
    },
    AcceptTrade {
        offer_id: u64,
    },
    DeclineTrade {
        offer_id: u64,
    },
    Bid {
        gem_id: u64,
        amount_minor: u64,
    },
    AcceptBid {
        gem_id: u64,
    },
    ToggleTrade {
        gem_id: u64,
        for_trade: bool,
    },
    TopUpUsdc,
}

pub struct DemoWorld {
    pub seed: u64,
    pub tick: u64,
    pub paused: bool,
    pub speed: f64,
    rng: ChaCha8Rng,
    chain: ChainBackend,
    players: Vec<PlayerState>,
    cards: Vec<CardState>,
    catalog_cursor: usize,
    next_gem_id: u64,
    next_event_id: u64,
    next_pending_id: u64,
    next_trade_id: u64,
    pending_ops: VecDeque<PendingOp>,
    trade_offers: Vec<TradeOffer>,
    recent_events: VecDeque<SimEvent>,
    total_volume_minor: u64,
    completed_trades_count: u64,
    value_history: VecDeque<ValuePoint>,
}

impl DemoWorld {
    pub fn new(seed: u64) -> Self {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let chain = ChainBackend::new(&mut rng);

        let mut world = Self {
            seed,
            tick: 0,
            paused: false,
            speed: 1.0,
            rng,
            chain,
            players: Vec::new(),
            cards: Vec::new(),
            catalog_cursor: 0,
            next_gem_id: 1,
            next_event_id: 1,
            next_pending_id: 1,
            next_trade_id: 1,
            pending_ops: VecDeque::new(),
            trade_offers: Vec::new(),
            recent_events: VecDeque::new(),
            total_volume_minor: 0,
            completed_trades_count: 0,
            value_history: VecDeque::new(),
        };

        // Seed 5 initial players with starter packs, listings, tradeable cards, and 2 minted gems.
        for (i, &(handle, color)) in BOT_HANDLES.iter().enumerate().take(INITIAL_PLAYERS) {
            let id = format!("p{}", i + 1);
            let pk = world
                .chain
                .register_player_wallet(&id, &mut world.rng, INITIAL_PLAYER_USDC);
            world.players.push(PlayerState {
                id: id.clone(),
                handle: handle.to_string(),
                color: color.to_string(),
                wallet_pubkey: pk.to_string(),
                usdc_minor: INITIAL_PLAYER_USDC,
                sleeping: false,
                sleep_ticks: 0,
                controlled_by_human: false,
                free_claims_remaining: 1,
                stats: PlayerStats {
                    packs_opened: 1,
                    trades: 0,
                    buys: 0,
                    sales: 0,
                    mints: 0,
                },
            });
            world.deal_cards(&id, 3);
        }

        // Pre-list a few cards and mark a few open to trade so the arena is vibrant on frame 1.
        let mut boot_events = Vec::new();
        for idx in 0..world.cards.len() {
            if idx % 3 == 0 {
                let price = world.cards[idx].estimated_value_minor;
                world.cards[idx].listed_price_minor = Some(price);
            } else if idx % 3 == 1 {
                world.cards[idx].for_trade = true;
            }
        }
        // Mint the first 2 legendary/mythic cards on-chain during genesis boot so Core NFTs exist immediately.
        let starter_mints: Vec<(String, u64)> = world
            .cards
            .iter()
            .take(2)
            .map(|c| (c.owner_id.clone(), c.gem_id))
            .collect();
        for (owner_id, gem_id) in starter_mints {
            let _ = world.do_mint(&owner_id, gem_id, &mut boot_events);
        }
        world.sync_balances();
        world.record_value_point();
        world
    }

    pub fn reset(&mut self, seed: u64) -> TickBroadcast {
        *self = Self::new(seed);
        let ev = self.push_event(
            "sim_reset",
            "settled",
            None,
            None,
            vec![],
            None,
            None,
            true,
            true,
            format!("Deterministic demo reset with seed #{seed}"),
        );
        TickBroadcast {
            snapshot: self.snapshot(),
            new_events: vec![ev],
        }
    }

    fn deal_cards(&mut self, owner_id: &str, count: usize) -> Vec<u64> {
        let mut dealt = Vec::new();
        for _ in 0..count {
            if self.catalog_cursor >= CATALOG.len() {
                break;
            }
            let entry = CATALOG[self.catalog_cursor];
            self.catalog_cursor += 1;
            let gem_id = self.next_gem_id;
            self.next_gem_id += 1;
            let jitter = self.rng.random_range(92u64..=112u64);
            let est = (entry.rarity.base_value_minor() * jitter / 100 / 10_000) * 10_000;
            self.cards.push(CardState {
                gem_id,
                article_id: entry.article_id.to_string(),
                title: entry.title.to_string(),
                category: entry.category.to_string(),
                rarity: entry.rarity,
                attack: entry.attack,
                defense: entry.defense,
                estimated_value_minor: est.max(100_000),
                owner_id: owner_id.to_string(),
                status: CardStatus::Offchain,
                mint_address: None,
                listed_price_minor: None,
                for_trade: false,
                locked: false,
                best_bid: None,
                notice_active: false,
                notice_ticks: 0,
            });
            dealt.push(gem_id);
        }
        dealt
    }

    fn sync_balances(&mut self) {
        for p in &mut self.players {
            p.usdc_minor = self.chain.player_usdc(&p.id);
        }
    }

    fn player_handle(&self, id: &str) -> String {
        self.players
            .iter()
            .find(|p| p.id == id)
            .map(|p| format!("@{}", p.handle))
            .unwrap_or_else(|| id.to_string())
    }

    fn record_value_point(&mut self) {
        let market_cap: u64 = self.cards.iter().map(|c| c.estimated_value_minor).sum();
        let avg = if self.cards.is_empty() {
            0
        } else {
            market_cap / self.cards.len() as u64
        };
        self.value_history.push_back(ValuePoint {
            tick: self.tick,
            market_cap_minor: market_cap,
            volume_minor: self.total_volume_minor,
            avg_card_minor: avg,
        });
        while self.value_history.len() > MAX_HISTORY {
            self.value_history.pop_front();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_event(
        &mut self,
        kind: &str,
        status: &str,
        from_player_id: Option<String>,
        to_player_id: Option<String>,
        gem_ids: Vec<u64>,
        amount_minor: Option<u64>,
        tx_signature: Option<String>,
        via_server: bool,
        via_chain: bool,
        summary: String,
    ) -> SimEvent {
        let ev = SimEvent {
            id: self.next_event_id,
            tick: self.tick,
            kind: kind.to_string(),
            status: status.to_string(),
            from_player_id,
            to_player_id,
            gem_ids,
            amount_minor,
            tx_signature,
            via_server,
            via_chain,
            summary,
        };
        self.next_event_id += 1;
        self.recent_events.push_back(ev.clone());
        while self.recent_events.len() > MAX_EVENTS {
            self.recent_events.pop_front();
        }
        ev
    }

    pub fn snapshot(&self) -> WorldSnapshot {
        let market_cap: u64 = self.cards.iter().map(|c| c.estimated_value_minor).sum();
        let minted_count = self
            .cards
            .iter()
            .filter(|c| c.status == CardStatus::Minted)
            .count();
        let offchain_count = self.cards.len() - minted_count;
        let active_listings_count = self
            .cards
            .iter()
            .filter(|c| c.listed_price_minor.is_some())
            .count();
        let active_bids_count = self.cards.iter().filter(|c| c.best_bid.is_some()).count();

        WorldSnapshot {
            seed: self.seed,
            tick: self.tick,
            paused: self.paused,
            speed: self.speed,
            players: self.players.clone(),
            cards: self.cards.clone(),
            trade_offers: self.trade_offers.clone(),
            pending_txs: self.pending_ops.iter().map(PendingOp::to_view).collect(),
            recent_events: self.recent_events.iter().cloned().collect(),
            metrics: MarketMetrics {
                total_market_cap_minor: market_cap,
                total_volume_minor: self.total_volume_minor,
                treasury_usdc_minor: self.chain.treasury_usdc(),
                sponsor_sol_lamports: self.chain.sponsor_lamports(),
                minted_count,
                offchain_count,
                active_listings_count,
                active_bids_count,
                pending_tx_count: self.pending_ops.len(),
                completed_trades_count: self.completed_trades_count,
                slot: self.chain.slot,
                tx_count: self.chain.tx_count,
                chain_halted: self.chain.halted,
                program_id: wikigems_program::ID.to_string(),
                usdc_mint: self.chain.usdc_mint.to_string(),
                value_history: self.value_history.iter().cloned().collect(),
            },
        }
    }

    // ------------------------------------------------------------------ Admin / Settings controls

    pub fn add_player(&mut self, custom_handle: Option<String>) -> Result<TickBroadcast, String> {
        if self.players.len() >= 12 {
            return Err("Maximum of 12 phones in the 3D arena reached.".into());
        }
        let idx = self.players.len();
        let (default_handle, color) = BOT_HANDLES[idx % BOT_HANDLES.len()];
        let clean_handle = custom_handle
            .map(|h| {
                h.trim()
                    .trim_start_matches('@')
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                    .take(16)
                    .collect::<String>()
                    .to_lowercase()
            })
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| {
                if self.players.iter().any(|p| p.handle == default_handle) {
                    format!("{default_handle}{}", idx + 1)
                } else {
                    default_handle.to_string()
                }
            });

        let id = format!("p{}", idx + 1);
        let pk = self
            .chain
            .register_player_wallet(&id, &mut self.rng, INITIAL_PLAYER_USDC);
        self.players.push(PlayerState {
            id: id.clone(),
            handle: clean_handle.clone(),
            color: color.to_string(),
            wallet_pubkey: pk.to_string(),
            usdc_minor: INITIAL_PLAYER_USDC,
            sleeping: false,
            sleep_ticks: 0,
            controlled_by_human: false,
            free_claims_remaining: 1,
            stats: PlayerStats {
                packs_opened: 1,
                trades: 0,
                buys: 0,
                sales: 0,
                mints: 0,
            },
        });
        let dealt = self.deal_cards(&id, 3);
        if let Some(&first_gem) = dealt.first() {
            if let Some(card) = self.cards.iter_mut().find(|c| c.gem_id == first_gem) {
                card.for_trade = true;
            }
        }
        self.sync_balances();
        self.record_value_point();
        let ev = self.push_event(
            "player_joined",
            "settled",
            None,
            Some(id),
            dealt,
            Some(INITIAL_PLAYER_USDC),
            None,
            true,
            false,
            format!("@{clean_handle} joined the arena with $25.00 USDC and a starter pack"),
        );
        Ok(TickBroadcast {
            snapshot: self.snapshot(),
            new_events: vec![ev],
        })
    }

    pub fn set_sleep(&mut self, player_id: &str, sleeping: bool) -> Result<TickBroadcast, String> {
        let player = self
            .players
            .iter_mut()
            .find(|p| p.id == player_id)
            .ok_or_else(|| "Player not found.".to_string())?;
        player.sleeping = sleeping;
        if !sleeping {
            player.sleep_ticks = 0;
        }
        let handle = player.handle.clone();
        let mut events = Vec::new();

        // Waking up cancels any active on-chain dormancy notices (if chain isn't halted).
        if !sleeping && !self.chain.halted {
            let noticed: Vec<u64> = self
                .cards
                .iter()
                .filter(|c| c.owner_id == player_id && c.notice_active)
                .map(|c| c.gem_id)
                .collect();
            for gem_id in noticed {
                if let Ok(sig) = self.chain.cancel_notice_onchain(gem_id, player_id) {
                    if let Some(card) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                        card.notice_active = false;
                        card.notice_ticks = 0;
                    }
                    events.push(self.push_event(
                        "notice_cancelled",
                        "settled",
                        Some(player_id.to_string()),
                        None,
                        vec![gem_id],
                        None,
                        Some(sig),
                        true,
                        true,
                        format!("@{handle} woke up and cancelled dormancy notice on gem #{gem_id}"),
                    ));
                }
            }
        }

        events.push(self.push_event(
            if sleeping {
                "player_sleep"
            } else {
                "player_wake"
            },
            "settled",
            Some(player_id.to_string()),
            None,
            vec![],
            None,
            None,
            false,
            false,
            if sleeping {
                format!("@{handle} went to sleep")
            } else {
                format!("@{handle} woke up")
            },
        ));
        Ok(TickBroadcast {
            snapshot: self.snapshot(),
            new_events: events,
        })
    }

    pub fn set_takeover(&mut self, player_id: &str, active: bool) -> Result<TickBroadcast, String> {
        if !self.players.iter().any(|p| p.id == player_id) {
            return Err("Player not found.".into());
        }
        for p in &mut self.players {
            if p.id == player_id {
                p.controlled_by_human = active;
                if active {
                    p.sleeping = false;
                    p.sleep_ticks = 0;
                }
            } else if active {
                p.controlled_by_human = false;
            }
        }
        let handle = self.player_handle(player_id);
        let ev = self.push_event(
            if active {
                "player_takeover"
            } else {
                "player_release"
            },
            "settled",
            Some(player_id.to_string()),
            None,
            vec![],
            None,
            None,
            false,
            false,
            if active {
                format!("You took control of {handle}")
            } else {
                format!("{handle} returned to autopilot")
            },
        );
        Ok(TickBroadcast {
            snapshot: self.snapshot(),
            new_events: vec![ev],
        })
    }

    pub fn set_chain_halted(&mut self, halted: bool) -> TickBroadcast {
        self.chain.halted = halted;
        let mut events = Vec::new();
        events.push(self.push_event(
            if halted {
                "chain_halted"
            } else {
                "chain_resumed"
            },
            "settled",
            None,
            None,
            vec![],
            None,
            None,
            true,
            true,
            if halted {
                "Solana chain HALTED — on-chain mints and USDC sales will queue and lock cards"
                    .to_string()
            } else {
                format!(
                    "Solana chain RESUMED — reconciling {} queued transaction(s)",
                    self.pending_ops.len()
                )
            },
        ));

        if !halted {
            self.drain_pending_ops(&mut events);
        }
        self.sync_balances();
        self.record_value_point();
        TickBroadcast {
            snapshot: self.snapshot(),
            new_events: events,
        }
    }

    // ------------------------------------------------------------------ Core Operations

    fn do_open_pack(&mut self, player_id: &str, events: &mut Vec<SimEvent>) -> Result<(), String> {
        let dealt = self.deal_cards(player_id, 3);
        if dealt.is_empty() {
            return Err("All 48 archive cards are already in circulation.".into());
        }
        if let Some(p) = self.players.iter_mut().find(|p| p.id == player_id) {
            p.stats.packs_opened += 1;
        }
        let handle = self.player_handle(player_id);
        events.push(self.push_event(
            "pack_open",
            "settled",
            None,
            Some(player_id.to_string()),
            dealt.clone(),
            None,
            None,
            true,
            false,
            format!("{handle} opened a pack ({} unique cards)", dealt.len()),
        ));
        Ok(())
    }

    fn do_mint(
        &mut self,
        owner_id: &str,
        gem_id: u64,
        events: &mut Vec<SimEvent>,
    ) -> Result<(), String> {
        let card = self
            .cards
            .iter()
            .find(|c| c.gem_id == gem_id)
            .ok_or_else(|| "Card not found.".to_string())?
            .clone();
        if card.owner_id != owner_id {
            return Err("You do not own this card.".into());
        }
        if card.status != CardStatus::Offchain {
            return Err("Card is already minted or minting.".into());
        }
        if card.locked {
            return Err("Card is locked by a pending chain operation.".into());
        }
        let free_left = self
            .players
            .iter()
            .find(|p| p.id == owner_id)
            .map_or(0, |p| p.free_claims_remaining);
        let paid = free_left == 0;
        if paid && self.chain.player_usdc(owner_id) < CLAIM_PRICE_USDC_MINOR {
            return Err("Not enough USDC ($0.25) to mint this card.".into());
        }

        let handle = self.player_handle(owner_id);
        if self.chain.halted {
            if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                c.locked = true;
                c.status = CardStatus::Minting;
            }
            let op_id = self.next_pending_id;
            self.next_pending_id += 1;
            let summary = format!("{handle} minting {} (waiting for chain)", card.title);
            self.pending_ops.push_back(PendingOp {
                id: op_id,
                queued_tick: self.tick,
                summary: summary.clone(),
                kind: PendingOpKind::Mint {
                    owner_id: owner_id.to_string(),
                    gem_id,
                    paid,
                },
            });
            events.push(self.push_event(
                "tx_queued",
                "queued",
                Some(owner_id.to_string()),
                None,
                vec![gem_id],
                Some(if paid { CLAIM_PRICE_USDC_MINOR } else { 0 }),
                None,
                true,
                true,
                summary,
            ));
            return Ok(());
        }

        let (sig, asset) = self.chain.mint_gem(gem_id, &card.title, owner_id, paid)?;
        if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
            c.status = CardStatus::Minted;
            c.mint_address = Some(asset);
            c.locked = false;
            c.listed_price_minor = None;
            c.for_trade = false;
            // On-chain Core status gives a slight collector valuation premium.
            c.estimated_value_minor = (c.estimated_value_minor * 115 / 100 / 10_000) * 10_000;
        }
        // Cancel off-chain trade offers involving this card.
        self.trade_offers
            .retain(|t| t.offered_gem_id != gem_id && t.requested_gem_id != gem_id);
        if let Some(p) = self.players.iter_mut().find(|p| p.id == owner_id) {
            p.stats.mints += 1;
            if !paid && p.free_claims_remaining > 0 {
                p.free_claims_remaining -= 1;
            }
        }
        events.push(self.push_event(
            "mint",
            "settled",
            Some(owner_id.to_string()),
            Some(owner_id.to_string()),
            vec![gem_id],
            Some(if paid { CLAIM_PRICE_USDC_MINOR } else { 0 }),
            Some(sig),
            true,
            true,
            format!(
                "{handle} minted {} on Solana Core ({})",
                card.title,
                if paid { "$0.25" } else { "Free claim" }
            ),
        ));
        Ok(())
    }

    fn do_list(
        &mut self,
        seller_id: &str,
        gem_id: u64,
        price_minor: Option<u64>,
        events: &mut Vec<SimEvent>,
    ) -> Result<(), String> {
        let card = self
            .cards
            .iter()
            .find(|c| c.gem_id == gem_id)
            .ok_or_else(|| "Card not found.".to_string())?
            .clone();
        if card.owner_id != seller_id {
            return Err("You do not own this card.".into());
        }
        if card.locked {
            return Err("Card is locked by a pending transaction.".into());
        }
        let handle = self.player_handle(seller_id);

        if let Some(price) = price_minor {
            if price < 100_000 {
                return Err("Minimum price is $0.10.".into());
            }
            if card.status == CardStatus::Minted {
                if self.chain.halted {
                    if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                        c.locked = true;
                    }
                    let op_id = self.next_pending_id;
                    self.next_pending_id += 1;
                    let summary = format!(
                        "{handle} listing {} on-chain for ${:.2} (queued)",
                        card.title,
                        price as f64 / 1_000_000.0
                    );
                    self.pending_ops.push_back(PendingOp {
                        id: op_id,
                        queued_tick: self.tick,
                        summary: summary.clone(),
                        kind: PendingOpKind::ListOnchain {
                            seller_id: seller_id.to_string(),
                            gem_id,
                            price_minor: price,
                        },
                    });
                    events.push(self.push_event(
                        "tx_queued",
                        "queued",
                        Some(seller_id.to_string()),
                        None,
                        vec![gem_id],
                        Some(price),
                        None,
                        true,
                        true,
                        summary,
                    ));
                    return Ok(());
                }
                let sig = self.chain.list_onchain(gem_id, seller_id, price)?;
                if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                    c.listed_price_minor = Some(price);
                }
                events.push(self.push_event(
                    "list",
                    "settled",
                    Some(seller_id.to_string()),
                    None,
                    vec![gem_id],
                    Some(price),
                    Some(sig),
                    true,
                    true,
                    format!(
                        "{handle} listed on-chain {} for ${:.2}",
                        card.title,
                        price as f64 / 1_000_000.0
                    ),
                ));
            } else {
                if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                    c.listed_price_minor = Some(price);
                }
                events.push(self.push_event(
                    "list",
                    "settled",
                    Some(seller_id.to_string()),
                    None,
                    vec![gem_id],
                    Some(price),
                    None,
                    true,
                    false,
                    format!(
                        "{handle} listed {} for ${:.2}",
                        card.title,
                        price as f64 / 1_000_000.0
                    ),
                ));
            }
        } else {
            if card.status == CardStatus::Minted && card.listed_price_minor.is_some() {
                if self.chain.halted {
                    return Err(
                        "Cannot cancel an on-chain listing while the chain is halted.".into(),
                    );
                }
                let _ = self.chain.cancel_listing_onchain(gem_id, seller_id);
            }
            if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                c.listed_price_minor = None;
            }
            events.push(self.push_event(
                "unlist",
                "settled",
                Some(seller_id.to_string()),
                None,
                vec![gem_id],
                None,
                None,
                true,
                card.status == CardStatus::Minted,
                format!("{handle} unlisted {}", card.title),
            ));
        }
        Ok(())
    }

    fn do_buy(
        &mut self,
        buyer_id: &str,
        gem_id: u64,
        events: &mut Vec<SimEvent>,
    ) -> Result<(), String> {
        let card = self
            .cards
            .iter()
            .find(|c| c.gem_id == gem_id)
            .ok_or_else(|| "Card not found.".to_string())?
            .clone();
        if card.locked {
            return Err("Card is locked by a pending transaction.".into());
        }
        let price = card
            .listed_price_minor
            .ok_or_else(|| "Card is not listed for sale.".to_string())?;
        if card.owner_id == buyer_id {
            return Err("Cannot buy your own card.".into());
        }
        if self.chain.player_usdc(buyer_id) < price {
            return Err("Insufficient USDC balance.".into());
        }
        let seller_id = card.owner_id.clone();
        let buyer_h = self.player_handle(buyer_id);
        let seller_h = self.player_handle(&seller_id);

        if self.chain.halted {
            if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                c.locked = true;
            }
            let op_id = self.next_pending_id;
            self.next_pending_id += 1;
            let summary = format!(
                "{buyer_h} buying {} from {seller_h} for ${:.2} (queued on halted chain)",
                card.title,
                price as f64 / 1_000_000.0
            );
            let kind = if card.status == CardStatus::Minted {
                PendingOpKind::BuyOnchain {
                    buyer_id: buyer_id.to_string(),
                    seller_id: seller_id.clone(),
                    gem_id,
                    price_minor: price,
                }
            } else {
                PendingOpKind::BuyOffchain {
                    buyer_id: buyer_id.to_string(),
                    seller_id: seller_id.clone(),
                    gem_id,
                    price_minor: price,
                }
            };
            self.pending_ops.push_back(PendingOp {
                id: op_id,
                queued_tick: self.tick,
                summary: summary.clone(),
                kind,
            });
            events.push(self.push_event(
                "tx_queued",
                "queued",
                Some(buyer_id.to_string()),
                Some(seller_id),
                vec![gem_id],
                Some(price),
                None,
                true,
                true,
                summary,
            ));
            return Ok(());
        }

        let sig = if card.status == CardStatus::Minted {
            self.chain
                .buy_onchain(gem_id, buyer_id, &seller_id, price)?
        } else {
            let (sig, _fee) = self
                .chain
                .settle_offchain_usdc_sale(buyer_id, &seller_id, price)?;
            sig
        };

        self.apply_sale_transfer(gem_id, buyer_id, &seller_id, price);
        events.push(self.push_event(
            "sale",
            "settled",
            Some(seller_id),
            Some(buyer_id.to_string()),
            vec![gem_id],
            Some(price),
            Some(sig),
            true,
            true,
            format!(
                "{buyer_h} bought {} from {seller_h} for ${:.2}",
                card.title,
                price as f64 / 1_000_000.0
            ),
        ));
        Ok(())
    }

    fn apply_sale_transfer(
        &mut self,
        gem_id: u64,
        buyer_id: &str,
        seller_id: &str,
        price_minor: u64,
    ) {
        if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
            c.owner_id = buyer_id.to_string();
            c.listed_price_minor = None;
            c.for_trade = false;
            c.locked = false;
            c.notice_active = false;
            c.notice_ticks = 0;
            // Market valuation updates toward realized sale price.
            c.estimated_value_minor =
                ((c.estimated_value_minor + price_minor * 2) / 3 / 10_000) * 10_000;
        }
        self.trade_offers
            .retain(|t| t.offered_gem_id != gem_id && t.requested_gem_id != gem_id);
        self.total_volume_minor = self.total_volume_minor.saturating_add(price_minor);
        self.completed_trades_count += 1;
        for p in &mut self.players {
            if p.id == buyer_id {
                p.stats.buys += 1;
            } else if p.id == seller_id {
                p.stats.sales += 1;
            }
        }
    }

    fn do_trade_swap(
        &mut self,
        proposer_id: &str,
        offered_gem_id: u64,
        requested_gem_id: u64,
        events: &mut Vec<SimEvent>,
    ) -> Result<(), String> {
        let offered = self
            .cards
            .iter()
            .find(|c| c.gem_id == offered_gem_id)
            .ok_or_else(|| "Offered card not found.".to_string())?
            .clone();
        let requested = self
            .cards
            .iter()
            .find(|c| c.gem_id == requested_gem_id)
            .ok_or_else(|| "Requested card not found.".to_string())?
            .clone();

        if offered.owner_id != proposer_id {
            return Err("You do not own the offered card.".into());
        }
        if requested.owner_id == proposer_id {
            return Err("Cannot trade with yourself.".into());
        }
        if offered.status != CardStatus::Offchain || requested.status != CardStatus::Offchain {
            return Err("Card-for-card swaps apply to unminted off-chain cards.".into());
        }
        if offered.locked || requested.locked {
            return Err("One of the cards is locked by a pending chain op.".into());
        }
        let counterparty_id = requested.owner_id.clone();
        let counterparty_is_human = self
            .players
            .iter()
            .find(|p| p.id == counterparty_id)
            .is_some_and(|p| p.controlled_by_human);
        let proposer_h = self.player_handle(proposer_id);
        let counter_h = self.player_handle(&counterparty_id);

        // If a bot targets the human player, queue an interactive trade offer for them to accept/decline.
        if counterparty_is_human {
            let offer_id = self.next_trade_id;
            self.next_trade_id += 1;
            self.trade_offers.push(TradeOffer {
                id: offer_id,
                proposer_id: proposer_id.to_string(),
                counterparty_id: counterparty_id.clone(),
                offered_gem_id,
                requested_gem_id,
                created_tick: self.tick,
            });
            events.push(self.push_event(
                "trade_offer",
                "pending",
                Some(proposer_id.to_string()),
                Some(counterparty_id),
                vec![offered_gem_id, requested_gem_id],
                None,
                None,
                true,
                false,
                format!(
                    "{proposer_h} offered {} for {counter_h}'s {}",
                    offered.title, requested.title
                ),
            ));
            return Ok(());
        }

        // Instant atomic off-chain swap (works even while Solana is halted!).
        self.execute_swap(
            proposer_id,
            &counterparty_id,
            offered_gem_id,
            requested_gem_id,
            &offered.title,
            &requested.title,
            events,
        );
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_swap(
        &mut self,
        proposer_id: &str,
        counterparty_id: &str,
        offered_gem_id: u64,
        requested_gem_id: u64,
        offered_title: &str,
        requested_title: &str,
        events: &mut Vec<SimEvent>,
    ) {
        for c in &mut self.cards {
            if c.gem_id == offered_gem_id {
                c.owner_id = counterparty_id.to_string();
                c.listed_price_minor = None;
                c.for_trade = false;
                c.estimated_value_minor = (c.estimated_value_minor * 104 / 100 / 10_000) * 10_000;
            } else if c.gem_id == requested_gem_id {
                c.owner_id = proposer_id.to_string();
                c.listed_price_minor = None;
                c.for_trade = false;
                c.estimated_value_minor = (c.estimated_value_minor * 104 / 100 / 10_000) * 10_000;
            }
        }
        self.trade_offers.retain(|t| {
            t.offered_gem_id != offered_gem_id
                && t.requested_gem_id != offered_gem_id
                && t.offered_gem_id != requested_gem_id
                && t.requested_gem_id != requested_gem_id
        });
        self.completed_trades_count += 1;
        for p in &mut self.players {
            if p.id == proposer_id || p.id == counterparty_id {
                p.stats.trades += 1;
            }
        }
        let p_h = self.player_handle(proposer_id);
        let c_h = self.player_handle(counterparty_id);
        events.push(self.push_event(
            "trade",
            "settled",
            Some(proposer_id.to_string()),
            Some(counterparty_id.to_string()),
            vec![offered_gem_id, requested_gem_id],
            None,
            None,
            true,
            false,
            format!("{p_h} swapped {offered_title} ↔ {requested_title} with {c_h}"),
        ));
    }

    fn do_place_bid(
        &mut self,
        bidder_id: &str,
        gem_id: u64,
        amount_minor: u64,
        events: &mut Vec<SimEvent>,
    ) -> Result<(), String> {
        let card = self
            .cards
            .iter()
            .find(|c| c.gem_id == gem_id)
            .ok_or_else(|| "Card not found.".to_string())?
            .clone();
        if card.status != CardStatus::Minted {
            return Err("On-chain bids require a minted Core card.".into());
        }
        if card.owner_id == bidder_id {
            return Err("Cannot bid on your own card.".into());
        }
        if card.locked {
            return Err("Card is locked by a pending chain op.".into());
        }
        if let Some(prev) = &card.best_bid {
            if amount_minor <= prev.amount_minor {
                return Err("Bid must exceed the current best bid.".into());
            }
        }
        if self.chain.player_usdc(bidder_id) < amount_minor {
            return Err("Insufficient USDC for bid escrow.".into());
        }
        let bidder_h = self.player_handle(bidder_id);
        if self.chain.halted {
            if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                c.locked = true;
            }
            let op_id = self.next_pending_id;
            self.next_pending_id += 1;
            let summary = format!(
                "{bidder_h} bidding ${:.2} on {} (queued)",
                amount_minor as f64 / 1_000_000.0,
                card.title
            );
            self.pending_ops.push_back(PendingOp {
                id: op_id,
                queued_tick: self.tick,
                summary: summary.clone(),
                kind: PendingOpKind::PlaceBid {
                    bidder_id: bidder_id.to_string(),
                    gem_id,
                    amount_minor,
                },
            });
            events.push(self.push_event(
                "tx_queued",
                "queued",
                Some(bidder_id.to_string()),
                Some(card.owner_id),
                vec![gem_id],
                Some(amount_minor),
                None,
                true,
                true,
                summary,
            ));
            return Ok(());
        }

        let prev_bidder = card.best_bid.as_ref().map(|b| b.bidder_id.as_str());
        let sig = self
            .chain
            .place_bid_onchain(gem_id, bidder_id, prev_bidder, amount_minor)?;
        let bidder_raw = self
            .players
            .iter()
            .find(|p| p.id == bidder_id)
            .map(|p| p.handle.clone())
            .unwrap_or_else(|| bidder_id.to_string());
        if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
            c.best_bid = Some(BidInfo {
                bidder_id: bidder_id.to_string(),
                bidder_handle: bidder_raw,
                amount_minor,
            });
            if amount_minor > c.estimated_value_minor {
                c.estimated_value_minor = amount_minor;
            }
        }
        events.push(self.push_event(
            "bid",
            "settled",
            Some(bidder_id.to_string()),
            Some(card.owner_id),
            vec![gem_id],
            Some(amount_minor),
            Some(sig),
            true,
            true,
            format!(
                "{bidder_h} escrowed ${:.2} bid on {}",
                amount_minor as f64 / 1_000_000.0,
                card.title
            ),
        ));
        Ok(())
    }

    fn do_accept_bid(
        &mut self,
        seller_id: &str,
        gem_id: u64,
        events: &mut Vec<SimEvent>,
    ) -> Result<(), String> {
        let card = self
            .cards
            .iter()
            .find(|c| c.gem_id == gem_id)
            .ok_or_else(|| "Card not found.".to_string())?
            .clone();
        if card.owner_id != seller_id {
            return Err("You do not own this card.".into());
        }
        if card.locked {
            return Err("Card is locked.".into());
        }
        let bid = card
            .best_bid
            .clone()
            .ok_or_else(|| "No active bid on this card.".to_string())?;
        let seller_h = self.player_handle(seller_id);
        let bidder_h = self.player_handle(&bid.bidder_id);

        if self.chain.halted {
            if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                c.locked = true;
            }
            let op_id = self.next_pending_id;
            self.next_pending_id += 1;
            let summary = format!(
                "{seller_h} accepting ${:.2} bid on {} (queued)",
                bid.amount_minor as f64 / 1_000_000.0,
                card.title
            );
            self.pending_ops.push_back(PendingOp {
                id: op_id,
                queued_tick: self.tick,
                summary: summary.clone(),
                kind: PendingOpKind::AcceptBid {
                    seller_id: seller_id.to_string(),
                    bidder_id: bid.bidder_id.clone(),
                    gem_id,
                    amount_minor: bid.amount_minor,
                },
            });
            events.push(self.push_event(
                "tx_queued",
                "queued",
                Some(seller_id.to_string()),
                Some(bid.bidder_id),
                vec![gem_id],
                Some(bid.amount_minor),
                None,
                true,
                true,
                summary,
            ));
            return Ok(());
        }

        let sig =
            self.chain
                .accept_bid_onchain(gem_id, seller_id, &bid.bidder_id, bid.amount_minor)?;
        if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
            c.best_bid = None;
        }
        self.apply_sale_transfer(gem_id, &bid.bidder_id, seller_id, bid.amount_minor);
        events.push(self.push_event(
            "bid_accepted",
            "settled",
            Some(seller_id.to_string()),
            Some(bid.bidder_id),
            vec![gem_id],
            Some(bid.amount_minor),
            Some(sig),
            true,
            true,
            format!(
                "{seller_h} accepted {bidder_h}'s ${:.2} bid for {}",
                bid.amount_minor as f64 / 1_000_000.0,
                card.title
            ),
        ));
        Ok(())
    }

    fn drain_pending_ops(&mut self, events: &mut Vec<SimEvent>) {
        let queued: Vec<PendingOp> = self.pending_ops.drain(..).collect();
        for op in queued {
            match op.kind {
                PendingOpKind::Mint {
                    owner_id,
                    gem_id,
                    paid,
                } => {
                    if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                        c.locked = false;
                        c.status = CardStatus::Offchain;
                    }
                    let title = self
                        .cards
                        .iter()
                        .find(|c| c.gem_id == gem_id)
                        .map(|c| c.title.clone())
                        .unwrap_or_default();
                    let handle = self.player_handle(&owner_id);
                    match self.chain.mint_gem(gem_id, &title, &owner_id, paid) {
                        Ok((sig, asset)) => {
                            if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                                c.status = CardStatus::Minted;
                                c.mint_address = Some(asset);
                                c.listed_price_minor = None;
                                c.for_trade = false;
                                c.estimated_value_minor =
                                    (c.estimated_value_minor * 115 / 100 / 10_000) * 10_000;
                            }
                            if let Some(p) = self.players.iter_mut().find(|p| p.id == owner_id) {
                                p.stats.mints += 1;
                                if !paid && p.free_claims_remaining > 0 {
                                    p.free_claims_remaining -= 1;
                                }
                            }
                            events.push(self.push_event(
                                "mint",
                                "settled",
                                Some(owner_id.clone()),
                                Some(owner_id),
                                vec![gem_id],
                                Some(if paid { CLAIM_PRICE_USDC_MINOR } else { 0 }),
                                Some(sig),
                                true,
                                true,
                                format!("Reconciled queued mint: {handle} minted {title}"),
                            ));
                        }
                        Err(err) => {
                            events.push(self.push_event(
                                "tx_failed",
                                "failed",
                                Some(owner_id),
                                None,
                                vec![gem_id],
                                None,
                                None,
                                true,
                                true,
                                format!("Queued mint failed for {title}: {err}"),
                            ));
                        }
                    }
                }
                PendingOpKind::BuyOffchain {
                    buyer_id,
                    seller_id,
                    gem_id,
                    price_minor,
                } => {
                    if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                        c.locked = false;
                    }
                    let title = self
                        .cards
                        .iter()
                        .find(|c| c.gem_id == gem_id)
                        .map(|c| c.title.clone())
                        .unwrap_or_default();
                    let buyer_h = self.player_handle(&buyer_id);
                    let seller_h = self.player_handle(&seller_id);
                    match self
                        .chain
                        .settle_offchain_usdc_sale(&buyer_id, &seller_id, price_minor)
                    {
                        Ok((sig, _)) => {
                            self.apply_sale_transfer(gem_id, &buyer_id, &seller_id, price_minor);
                            events.push(self.push_event(
                                "sale",
                                "settled",
                                Some(seller_id),
                                Some(buyer_id),
                                vec![gem_id],
                                Some(price_minor),
                                Some(sig),
                                true,
                                true,
                                format!(
                                    "Reconciled queued sale: {buyer_h} bought {title} from {seller_h}"
                                ),
                            ));
                        }
                        Err(err) => {
                            events.push(self.push_event(
                                "tx_failed",
                                "failed",
                                Some(buyer_id),
                                Some(seller_id),
                                vec![gem_id],
                                Some(price_minor),
                                None,
                                true,
                                true,
                                format!("Queued purchase failed for {title}: {err}"),
                            ));
                        }
                    }
                }
                PendingOpKind::BuyOnchain {
                    buyer_id,
                    seller_id,
                    gem_id,
                    price_minor,
                } => {
                    if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                        c.locked = false;
                    }
                    let title = self
                        .cards
                        .iter()
                        .find(|c| c.gem_id == gem_id)
                        .map(|c| c.title.clone())
                        .unwrap_or_default();
                    match self
                        .chain
                        .buy_onchain(gem_id, &buyer_id, &seller_id, price_minor)
                    {
                        Ok(sig) => {
                            self.apply_sale_transfer(gem_id, &buyer_id, &seller_id, price_minor);
                            events.push(self.push_event(
                                "sale",
                                "settled",
                                Some(seller_id),
                                Some(buyer_id),
                                vec![gem_id],
                                Some(price_minor),
                                Some(sig),
                                true,
                                true,
                                format!("Reconciled queued on-chain buy for {title}"),
                            ));
                        }
                        Err(err) => {
                            events.push(self.push_event(
                                "tx_failed",
                                "failed",
                                Some(buyer_id),
                                Some(seller_id),
                                vec![gem_id],
                                Some(price_minor),
                                None,
                                true,
                                true,
                                format!("Queued on-chain buy failed for {title}: {err}"),
                            ));
                        }
                    }
                }
                PendingOpKind::ListOnchain {
                    seller_id,
                    gem_id,
                    price_minor,
                } => {
                    if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                        c.locked = false;
                    }
                    if let Ok(sig) = self.chain.list_onchain(gem_id, &seller_id, price_minor) {
                        if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                            c.listed_price_minor = Some(price_minor);
                        }
                        events.push(self.push_event(
                            "list",
                            "settled",
                            Some(seller_id),
                            None,
                            vec![gem_id],
                            Some(price_minor),
                            Some(sig),
                            true,
                            true,
                            format!("Reconciled queued on-chain listing for gem #{gem_id}"),
                        ));
                    }
                }
                PendingOpKind::PlaceBid {
                    bidder_id,
                    gem_id,
                    amount_minor,
                } => {
                    if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                        c.locked = false;
                    }
                    let _ = self.do_place_bid(&bidder_id, gem_id, amount_minor, events);
                }
                PendingOpKind::AcceptBid {
                    seller_id, gem_id, ..
                } => {
                    if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                        c.locked = false;
                    }
                    let _ = self.do_accept_bid(&seller_id, gem_id, events);
                }
            }
        }
    }

    // ------------------------------------------------------------------ Human Player Actions

    pub fn perform_human_action(
        &mut self,
        player_id: &str,
        action: PlayerAction,
    ) -> Result<TickBroadcast, String> {
        let player = self
            .players
            .iter()
            .find(|p| p.id == player_id)
            .ok_or_else(|| "Player not found.".to_string())?;
        if !player.controlled_by_human {
            return Err("Take over this player first to act for them.".into());
        }
        let mut events = Vec::new();
        match action {
            PlayerAction::OpenPack => self.do_open_pack(player_id, &mut events)?,
            PlayerAction::Mint { gem_id } => self.do_mint(player_id, gem_id, &mut events)?,
            PlayerAction::List {
                gem_id,
                price_minor,
            } => self.do_list(player_id, gem_id, price_minor, &mut events)?,
            PlayerAction::Buy { gem_id } => self.do_buy(player_id, gem_id, &mut events)?,
            PlayerAction::Trade {
                offered_gem_id,
                requested_gem_id,
            } => self.do_trade_swap(player_id, offered_gem_id, requested_gem_id, &mut events)?,
            PlayerAction::AcceptTrade { offer_id } => {
                let offer = self
                    .trade_offers
                    .iter()
                    .find(|t| t.id == offer_id && t.counterparty_id == player_id)
                    .ok_or_else(|| "Trade offer not found.".to_string())?
                    .clone();
                let offered = self
                    .cards
                    .iter()
                    .find(|c| c.gem_id == offer.offered_gem_id)
                    .ok_or_else(|| "Offered card missing.".to_string())?
                    .clone();
                let requested = self
                    .cards
                    .iter()
                    .find(|c| c.gem_id == offer.requested_gem_id)
                    .ok_or_else(|| "Requested card missing.".to_string())?
                    .clone();
                if offered.owner_id != offer.proposer_id
                    || requested.owner_id != player_id
                    || offered.locked
                    || requested.locked
                {
                    self.trade_offers.retain(|t| t.id != offer_id);
                    return Err("Trade is no longer valid.".into());
                }
                self.execute_swap(
                    &offer.proposer_id,
                    player_id,
                    offer.offered_gem_id,
                    offer.requested_gem_id,
                    &offered.title,
                    &requested.title,
                    &mut events,
                );
            }
            PlayerAction::DeclineTrade { offer_id } => {
                self.trade_offers
                    .retain(|t| !(t.id == offer_id && t.counterparty_id == player_id));
                let handle = self.player_handle(player_id);
                events.push(self.push_event(
                    "trade_declined",
                    "settled",
                    Some(player_id.to_string()),
                    None,
                    vec![],
                    None,
                    None,
                    true,
                    false,
                    format!("{handle} declined a trade offer"),
                ));
            }
            PlayerAction::Bid {
                gem_id,
                amount_minor,
            } => self.do_place_bid(player_id, gem_id, amount_minor, &mut events)?,
            PlayerAction::AcceptBid { gem_id } => {
                self.do_accept_bid(player_id, gem_id, &mut events)?;
            }
            PlayerAction::ToggleTrade { gem_id, for_trade } => {
                let card = self
                    .cards
                    .iter_mut()
                    .find(|c| c.gem_id == gem_id && c.owner_id == player_id)
                    .ok_or_else(|| "Card not found.".to_string())?;
                if card.status != CardStatus::Offchain {
                    return Err("Only off-chain cards can be toggled for trade.".into());
                }
                card.for_trade = for_trade;
                let title = card.title.clone();
                let handle = self.player_handle(player_id);
                events.push(self.push_event(
                    "toggle_trade",
                    "settled",
                    Some(player_id.to_string()),
                    None,
                    vec![gem_id],
                    None,
                    None,
                    true,
                    false,
                    format!(
                        "{handle} {} {title} for card swaps",
                        if for_trade { "opened" } else { "closed" }
                    ),
                ));
            }
            PlayerAction::TopUpUsdc => {
                if let Some(pk) = self.chain.player_pubkey(player_id) {
                    self.chain.credit_usdc(pk, INITIAL_PLAYER_USDC);
                    let handle = self.player_handle(player_id);
                    events.push(self.push_event(
                        "faucet",
                        "settled",
                        None,
                        Some(player_id.to_string()),
                        vec![],
                        Some(INITIAL_PLAYER_USDC),
                        None,
                        false,
                        true,
                        format!("Simulated +$25.00 USDC credited to {handle}"),
                    ));
                }
            }
        }
        self.sync_balances();
        self.record_value_point();
        Ok(TickBroadcast {
            snapshot: self.snapshot(),
            new_events: events,
        })
    }

    // ------------------------------------------------------------------ Deterministic Autonomous Step

    pub fn step_tick(&mut self) -> TickBroadcast {
        self.tick += 1;
        let mut events = Vec::new();

        // Advance sleep counters for sleeping players.
        for p in &mut self.players {
            if p.sleeping {
                p.sleep_ticks += 1;
            }
        }

        // Check dormancy on sleeping players' minted cards (real Anchor post_notice & reclaim!).
        self.process_dormancy(&mut events);

        // Pick awake autonomous players.
        let bot_ids: Vec<String> = self
            .players
            .iter()
            .filter(|p| !p.sleeping && !p.controlled_by_human)
            .map(|p| p.id.clone())
            .collect();

        if !bot_ids.is_empty() {
            // Execute 1 primary deterministic action per tick so animations read cleanly in 3D.
            let actor_idx = self.rng.random_range(0..bot_ids.len());
            let actor_id = bot_ids[actor_idx].clone();
            self.run_bot_turn(&actor_id, &mut events);
        }

        // Gentle deterministic market drift (+/- 2%) so valuation chart pulses realistically.
        if !self.cards.is_empty() {
            let idx = self.rng.random_range(0..self.cards.len());
            let delta = self.rng.random_range(98u64..=103u64);
            let next = (self.cards[idx].estimated_value_minor * delta / 100 / 10_000) * 10_000;
            self.cards[idx].estimated_value_minor = next.max(100_000);
        }

        self.sync_balances();
        self.record_value_point();
        TickBroadcast {
            snapshot: self.snapshot(),
            new_events: events,
        }
    }

    fn process_dormancy(&mut self, events: &mut Vec<SimEvent>) {
        if self.chain.halted {
            return;
        }
        let sleepers: Vec<String> = self
            .players
            .iter()
            .filter(|p| p.sleeping && p.sleep_ticks >= 6)
            .map(|p| p.id.clone())
            .collect();
        if sleepers.is_empty() {
            return;
        }

        // 1. Reclaim any card whose notice has stood for 5 demo ticks and has a standing bid.
        let reclaim_candidates: Vec<(u64, String, String, u64, String)> = self
            .cards
            .iter()
            .filter(|c| {
                c.status == CardStatus::Minted
                    && c.notice_active
                    && c.notice_ticks >= 5
                    && sleepers.contains(&c.owner_id)
                    && c.best_bid.is_some()
                    && !c.locked
            })
            .map(|c| {
                let bid = c.best_bid.as_ref().unwrap();
                (
                    c.gem_id,
                    c.owner_id.clone(),
                    bid.bidder_id.clone(),
                    bid.amount_minor,
                    c.title.clone(),
                )
            })
            .collect();

        for (gem_id, owner_id, bidder_id, amount, title) in reclaim_candidates.into_iter().take(1) {
            if let Ok(sig) = self
                .chain
                .reclaim_onchain(gem_id, &owner_id, &bidder_id, amount)
            {
                if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                    c.best_bid = None;
                }
                self.apply_sale_transfer(gem_id, &bidder_id, &owner_id, amount);
                let o_h = self.player_handle(&owner_id);
                let b_h = self.player_handle(&bidder_id);
                events.push(self.push_event(
                    "reclaim",
                    "settled",
                    Some(owner_id),
                    Some(bidder_id),
                    vec![gem_id],
                    Some(amount),
                    Some(sig),
                    true,
                    true,
                    format!(
                        "Dormancy reclaim: {title} sold to {b_h} for ${:.2} (100% paid to sleeping {o_h})",
                        amount as f64 / 1_000_000.0
                    ),
                ));
                return;
            }
        }

        // 2. Advance active notice ticks.
        for c in &mut self.cards {
            if c.notice_active && sleepers.contains(&c.owner_id) {
                c.notice_ticks += 1;
            }
        }

        // 3. Post a new dormancy notice on a sleeping player's minted card if it has a bid.
        let notice_target: Option<(u64, String, String)> = self
            .cards
            .iter()
            .find(|c| {
                c.status == CardStatus::Minted
                    && !c.notice_active
                    && !c.locked
                    && sleepers.contains(&c.owner_id)
                    && c.best_bid.is_some()
            })
            .map(|c| (c.gem_id, c.owner_id.clone(), c.title.clone()));

        if let Some((gem_id, owner_id, title)) = notice_target {
            if let Ok(sig) = self.chain.post_notice_onchain(gem_id) {
                if let Some(c) = self.cards.iter_mut().find(|c| c.gem_id == gem_id) {
                    c.notice_active = true;
                    c.notice_ticks = 0;
                }
                let o_h = self.player_handle(&owner_id);
                events.push(self.push_event(
                    "notice_posted",
                    "settled",
                    None,
                    Some(owner_id),
                    vec![gem_id],
                    None,
                    Some(sig),
                    true,
                    true,
                    format!("30-day dormancy notice posted on sleeping {o_h}'s {title}"),
                ));
            }
        }
    }

    fn run_bot_turn(&mut self, actor_id: &str, events: &mut Vec<SimEvent>) {
        // Keep bots solvent in long demo sessions.
        if self.chain.player_usdc(actor_id) < 1_500_000 {
            if let Some(pk) = self.chain.player_pubkey(actor_id) {
                self.chain.credit_usdc(pk, 10_000_000);
            }
        }

        let roll: u32 = self.rng.random_range(0..100);

        // 1. Card-for-card trade (24% chance) — works even while Solana is halted!
        if roll < 24 && self.try_bot_trade(actor_id, events) {
            return;
        }
        // 2. Buy a listed card (26% chance)
        if roll < 50 && self.try_bot_buy(actor_id, events) {
            return;
        }
        // 3. Mint an off-chain card on-chain (18% chance)
        if roll < 68 && self.try_bot_mint(actor_id, events) {
            return;
        }
        // 4. Place or accept a bid on a minted card (14% chance)
        if roll < 82 && self.try_bot_bid_or_accept(actor_id, events) {
            return;
        }
        // 5. List a card for USDC or open a pack (18% chance)
        if roll < 92 && self.try_bot_list(actor_id, events) {
            return;
        }
        if self.catalog_cursor < CATALOG.len() && self.do_open_pack(actor_id, events).is_ok() {
            return;
        }
        // Fallback: try trade, buy, or list so every tick stays lively.
        if self.try_bot_trade(actor_id, events) {
            return;
        }
        if self.try_bot_buy(actor_id, events) {
            return;
        }
        let _ = self.try_bot_list(actor_id, events);
    }

    fn try_bot_trade(&mut self, actor_id: &str, events: &mut Vec<SimEvent>) -> bool {
        let my_cards: Vec<u64> = self
            .cards
            .iter()
            .filter(|c| c.owner_id == actor_id && c.status == CardStatus::Offchain && !c.locked)
            .map(|c| c.gem_id)
            .collect();
        if my_cards.is_empty() {
            return false;
        }
        let awake_ids: Vec<String> = self
            .players
            .iter()
            .filter(|p| !p.sleeping && p.id != actor_id)
            .map(|p| p.id.clone())
            .collect();
        let target_cards: Vec<u64> = self
            .cards
            .iter()
            .filter(|c| {
                c.status == CardStatus::Offchain
                    && !c.locked
                    && awake_ids.contains(&c.owner_id)
                    && (c.for_trade || c.listed_price_minor.is_none())
            })
            .map(|c| c.gem_id)
            .collect();
        if target_cards.is_empty() {
            return false;
        }
        let offered = my_cards[self.rng.random_range(0..my_cards.len())];
        let requested = target_cards[self.rng.random_range(0..target_cards.len())];
        self.do_trade_swap(actor_id, offered, requested, events)
            .is_ok()
    }

    fn try_bot_buy(&mut self, actor_id: &str, events: &mut Vec<SimEvent>) -> bool {
        let balance = self.chain.player_usdc(actor_id);
        let listings: Vec<u64> = self
            .cards
            .iter()
            .filter(|c| {
                c.owner_id != actor_id
                    && !c.locked
                    && c.listed_price_minor.is_some_and(|p| p <= balance)
            })
            .map(|c| c.gem_id)
            .collect();
        if listings.is_empty() {
            return false;
        }
        let gem_id = listings[self.rng.random_range(0..listings.len())];
        self.do_buy(actor_id, gem_id, events).is_ok()
    }

    fn try_bot_mint(&mut self, actor_id: &str, events: &mut Vec<SimEvent>) -> bool {
        let candidates: Vec<u64> = self
            .cards
            .iter()
            .filter(|c| c.owner_id == actor_id && c.status == CardStatus::Offchain && !c.locked)
            .map(|c| c.gem_id)
            .collect();
        if candidates.is_empty() {
            return false;
        }
        let gem_id = candidates[self.rng.random_range(0..candidates.len())];
        self.do_mint(actor_id, gem_id, events).is_ok()
    }

    fn try_bot_bid_or_accept(&mut self, actor_id: &str, events: &mut Vec<SimEvent>) -> bool {
        // First check if actor owns a minted card with an attractive bid to accept.
        let acceptable: Vec<u64> = self
            .cards
            .iter()
            .filter(|c| {
                c.owner_id == actor_id
                    && c.status == CardStatus::Minted
                    && !c.locked
                    && c.best_bid.is_some()
            })
            .map(|c| c.gem_id)
            .collect();
        if !acceptable.is_empty() && self.rng.random_range(0..100) < 45 {
            let gem_id = acceptable[self.rng.random_range(0..acceptable.len())];
            return self.do_accept_bid(actor_id, gem_id, events).is_ok();
        }

        // Otherwise place a bid on another player's minted card (preferring sleeping owners to showcase dormancy!).
        let balance = self.chain.player_usdc(actor_id);
        let minted: Vec<(u64, u64)> = self
            .cards
            .iter()
            .filter(|c| c.owner_id != actor_id && c.status == CardStatus::Minted && !c.locked)
            .map(|c| {
                let next_bid = c
                    .best_bid
                    .as_ref()
                    .map(|b| b.amount_minor + 250_000)
                    .unwrap_or_else(|| (c.estimated_value_minor * 90 / 100 / 10_000) * 10_000)
                    .max(250_000);
                (c.gem_id, next_bid)
            })
            .filter(|(_, amount)| *amount <= balance)
            .collect();
        if minted.is_empty() {
            return false;
        }
        let (gem_id, amount) = minted[self.rng.random_range(0..minted.len())];
        self.do_place_bid(actor_id, gem_id, amount, events).is_ok()
    }

    fn try_bot_list(&mut self, actor_id: &str, events: &mut Vec<SimEvent>) -> bool {
        let candidates: Vec<(u64, u64)> = self
            .cards
            .iter()
            .filter(|c| c.owner_id == actor_id && c.listed_price_minor.is_none() && !c.locked)
            .map(|c| (c.gem_id, c.estimated_value_minor))
            .collect();
        if candidates.is_empty() {
            return false;
        }
        let (gem_id, est) = candidates[self.rng.random_range(0..candidates.len())];
        let mult = self.rng.random_range(95u64..=118u64);
        let price = ((est * mult / 100) / 10_000 * 10_000).max(150_000);
        self.do_list(actor_id, gem_id, Some(price), events).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulation_is_strictly_deterministic_for_same_seed() {
        let mut a = DemoWorld::new(42);
        let mut b = DemoWorld::new(42);
        for _ in 0..20 {
            a.step_tick();
            b.step_tick();
        }
        let snap_a = serde_json::to_string(&a.snapshot()).unwrap();
        let snap_b = serde_json::to_string(&b.snapshot()).unwrap();
        assert_eq!(snap_a, snap_b);
        assert!(a.snapshot().metrics.minted_count >= 2);
        assert!(a.snapshot().metrics.tx_count >= 3);
    }

    #[test]
    fn halting_chain_queues_onchain_ops_and_resuming_reconciles() {
        let mut world = DemoWorld::new(7);
        world.set_chain_halted(true);
        assert!(world.snapshot().metrics.chain_halted);

        // Take over p1 and attempt to mint an off-chain card while halted.
        world.set_takeover("p1", true).unwrap();
        let offchain_gem = world
            .snapshot()
            .cards
            .iter()
            .find(|c| c.owner_id == "p1" && c.status == CardStatus::Offchain)
            .expect("p1 has offchain card")
            .gem_id;

        world
            .perform_human_action(
                "p1",
                PlayerAction::Mint {
                    gem_id: offchain_gem,
                },
            )
            .unwrap();
        let halted_snap = world.snapshot();
        assert_eq!(halted_snap.metrics.pending_tx_count, 1);
        assert!(
            halted_snap
                .cards
                .iter()
                .find(|c| c.gem_id == offchain_gem)
                .unwrap()
                .locked
        );

        // Resume chain -> queued mint executes in LiteSVM and settles!
        world.set_chain_halted(false);
        let resumed_snap = world.snapshot();
        assert_eq!(resumed_snap.metrics.pending_tx_count, 0);
        let card = resumed_snap
            .cards
            .iter()
            .find(|c| c.gem_id == offchain_gem)
            .unwrap();
        assert_eq!(card.status, CardStatus::Minted);
        assert!(!card.locked);
        assert!(card.mint_address.is_some());
    }

    #[test]
    fn add_player_and_sleep_toggle_work() {
        let mut world = DemoWorld::new(99);
        assert_eq!(world.snapshot().players.len(), 5);
        world.add_player(Some("galois".into())).unwrap();
        assert_eq!(world.snapshot().players.len(), 6);
        assert_eq!(world.snapshot().players[5].handle, "galois");

        world.set_sleep("p6", true).unwrap();
        assert!(world.snapshot().players[5].sleeping);
        world.set_sleep("p6", false).unwrap();
        assert!(!world.snapshot().players[5].sleeping);
    }
}
