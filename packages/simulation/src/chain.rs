#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::path::PathBuf;

use anchor_lang::{prelude::Pubkey, InstructionData, ToAccountMetas};
use anchor_spl::{associated_token::get_associated_token_address, token::spl_token};
use litesvm::{types::TransactionResult, LiteSVM};
use rand::Rng;
use rand_chacha::ChaCha8Rng;
use solana_account::Account;
use solana_clock::Clock;
use solana_keypair::Keypair;
use solana_message::{Instruction, Message};
use solana_program_option::COption;
use solana_program_pack::Pack;
use solana_signer::Signer;
use solana_transaction::Transaction;
use wikigems_program::{
    accounts, instruction, InitializeArgs, AUTHORITY_SEED, BID_SEED, BID_VAULT_SEED,
    COLLECTION_SEED, CONFIG_SEED, GEM_SEED, LISTING_SEED, NOTICE_SEED,
};

pub const LAMPORTS_PER_SOL: u64 = 1_000_000_000;
pub const USDC_DECIMALS: u8 = 6;
pub const FEE_BPS: u16 = 250; // 2.5%
pub const CLAIM_PRICE_USDC_MINOR: u64 = 250_000; // $0.25
const UPGRADEABLE_LOADER: Pubkey = anchor_lang::solana_program::bpf_loader_upgradeable::ID;

pub fn pda(seeds: &[&[u8]]) -> Pubkey {
    Pubkey::find_program_address(seeds, &wikigems_program::ID).0
}

pub fn config_pda() -> Pubkey {
    pda(&[CONFIG_SEED])
}

pub fn authority_pda() -> Pubkey {
    pda(&[AUTHORITY_SEED])
}

pub fn collection_pda() -> Pubkey {
    pda(&[COLLECTION_SEED])
}

pub fn gem_pda(gem_id: u64) -> Pubkey {
    pda(&[GEM_SEED, &gem_id.to_le_bytes()])
}

pub fn listing_pda(asset: Pubkey) -> Pubkey {
    pda(&[LISTING_SEED, asset.as_ref()])
}

pub fn bid_pda(asset: Pubkey) -> Pubkey {
    pda(&[BID_SEED, asset.as_ref()])
}

pub fn vault_pda(asset: Pubkey) -> Pubkey {
    pda(&[BID_VAULT_SEED, asset.as_ref()])
}

pub fn notice_pda(asset: Pubkey) -> Pubkey {
    pda(&[NOTICE_SEED, asset.as_ref()])
}

fn program_data_address() -> Pubkey {
    Pubkey::find_program_address(&[wikigems_program::ID.as_ref()], &UPGRADEABLE_LOADER).0
}

fn ix(accounts: impl ToAccountMetas, data: impl InstructionData) -> Instruction {
    Instruction {
        program_id: wikigems_program::ID,
        accounts: accounts.to_account_metas(None),
        data: data.data(),
    }
}

pub fn deterministic_keypair(rng: &mut ChaCha8Rng) -> Keypair {
    let mut seed = [0u8; 32];
    rng.fill_bytes(&mut seed);
    Keypair::new_from_array(seed)
}

fn locate_binary(env_var: &str, candidates: &[&str]) -> Vec<u8> {
    if let Ok(explicit) = std::env::var(env_var) {
        if let Ok(bytes) = std::fs::read(&explicit) {
            return bytes;
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for rel in candidates {
        let from_manifest = manifest_dir.join(rel);
        if let Ok(bytes) = std::fs::read(&from_manifest) {
            return bytes;
        }
        if let Ok(bytes) = std::fs::read(rel) {
            return bytes;
        }
    }
    panic!(
        "Missing Solana program binary ({env_var}). Run `bun run build:program` and `bun scripts/fetch-test-programs.ts`."
    );
}

pub struct ChainBackend {
    pub svm: LiteSVM,
    pub deployer: Keypair,
    pub admin: Keypair,
    pub mint_authority: Keypair,
    pub sponsor: Keypair,
    pub treasury_owner: Keypair,
    pub usdc_mint: Pubkey,
    pub wallets: HashMap<String, Keypair>,
    pub slot: u64,
    pub halted: bool,
    pub tx_count: u64,
}

impl ChainBackend {
    pub fn new(rng: &mut ChaCha8Rng) -> Self {
        let program_bytes = locate_binary(
            "WIKIGEMS_PROGRAM_SO",
            &[
                "../../target/deploy/wikigems_program.so",
                "target/deploy/wikigems_program.so",
            ],
        );
        let core_bytes = locate_binary(
            "MPL_CORE_SO",
            &[
                "../../programs/wikigems/tests/fixtures/mpl_core.so",
                "programs/wikigems/tests/fixtures/mpl_core.so",
            ],
        );

        let mut svm = LiteSVM::new();
        svm.add_program(wikigems_program::ID, &program_bytes)
            .expect("load wikigems_program.so");
        svm.add_program(mpl_core::ID, &core_bytes)
            .expect("load mpl_core.so");

        let deployer = deterministic_keypair(rng);
        let admin = deterministic_keypair(rng);
        let mint_authority = deterministic_keypair(rng);
        let sponsor = deterministic_keypair(rng);
        let treasury_owner = deterministic_keypair(rng);
        let usdc_mint = deterministic_keypair(rng).pubkey();

        let mut chain = Self {
            svm,
            deployer,
            admin,
            mint_authority,
            sponsor,
            treasury_owner,
            usdc_mint,
            wallets: HashMap::new(),
            slot: 100,
            halted: false,
            tx_count: 0,
        };

        chain.create_usdc_mint();
        let treasury_owner_pk = chain.treasury_owner.pubkey();
        chain.set_usdc(treasury_owner_pk, 0);
        chain
            .svm
            .airdrop(&chain.sponsor.pubkey(), 100 * LAMPORTS_PER_SOL)
            .expect("airdrop sponsor");
        chain.set_upgrade_authority(chain.deployer.pubkey());
        chain.initialize().expect("initialize wikigems_program");
        chain
    }

    fn set_upgrade_authority(&mut self, authority: Pubkey) {
        let program_data = program_data_address();
        let mut account = self.svm.get_account(&program_data).expect("program data");
        account.data[12] = 1;
        account.data[13..45].copy_from_slice(authority.as_ref());
        self.svm
            .set_account(program_data, account)
            .expect("set upgrade authority");
    }

    fn write_token_program_account(&mut self, address: Pubkey, data: Vec<u8>) {
        let lamports = self.svm.minimum_balance_for_rent_exemption(data.len());
        self.svm
            .set_account(
                address,
                Account {
                    lamports,
                    data,
                    owner: spl_token::ID,
                    executable: false,
                    rent_epoch: 0,
                },
            )
            .expect("write token account");
    }

    fn create_usdc_mint(&mut self) {
        let mint = spl_token::state::Mint {
            mint_authority: COption::Some(self.mint_authority.pubkey()),
            supply: 0,
            decimals: USDC_DECIMALS,
            is_initialized: true,
            freeze_authority: COption::None,
        };
        let mut data = vec![0; spl_token::state::Mint::LEN];
        mint.pack_into_slice(&mut data);
        self.write_token_program_account(self.usdc_mint, data);
    }

    pub fn ata(&self, owner: Pubkey) -> Pubkey {
        get_associated_token_address(&owner, &self.usdc_mint)
    }

    pub fn treasury_ata(&self) -> Pubkey {
        self.ata(self.treasury_owner.pubkey())
    }

    pub fn set_usdc(&mut self, owner: Pubkey, amount: u64) -> Pubkey {
        let address = self.ata(owner);
        let account = spl_token::state::Account {
            mint: self.usdc_mint,
            owner,
            amount,
            delegate: COption::None,
            state: spl_token::state::AccountState::Initialized,
            is_native: COption::None,
            delegated_amount: 0,
            close_authority: COption::None,
        };
        let mut data = vec![0; spl_token::state::Account::LEN];
        account.pack_into_slice(&mut data);
        self.write_token_program_account(address, data);
        address
    }

    pub fn credit_usdc(&mut self, owner: Pubkey, add_minor: u64) -> u64 {
        let next = self.usdc(owner).saturating_add(add_minor);
        self.set_usdc(owner, next);
        next
    }

    pub fn usdc(&self, owner: Pubkey) -> u64 {
        let ata = self.ata(owner);
        self.svm
            .get_account(&ata)
            .filter(|a| a.lamports > 0)
            .and_then(|a| spl_token::state::Account::unpack(&a.data).ok())
            .map_or(0, |acc| acc.amount)
    }

    pub fn treasury_usdc(&self) -> u64 {
        self.usdc(self.treasury_owner.pubkey())
    }

    pub fn sponsor_lamports(&self) -> u64 {
        self.svm
            .get_account(&self.sponsor.pubkey())
            .map_or(0, |a| a.lamports)
    }

    pub fn register_player_wallet(
        &mut self,
        player_id: &str,
        rng: &mut ChaCha8Rng,
        initial_usdc: u64,
    ) -> Pubkey {
        let kp = deterministic_keypair(rng);
        let pk = kp.pubkey();
        self.set_usdc(pk, initial_usdc);
        self.wallets.insert(player_id.to_string(), kp);
        pk
    }

    pub fn player_pubkey(&self, player_id: &str) -> Option<Pubkey> {
        self.wallets.get(player_id).map(|k| k.pubkey())
    }

    pub fn player_usdc(&self, player_id: &str) -> u64 {
        self.player_pubkey(player_id).map_or(0, |pk| self.usdc(pk))
    }

    fn send(
        &mut self,
        instructions: &[Instruction],
        signers: &[&Keypair],
    ) -> Result<String, String> {
        if self.halted {
            return Err("Chain is halted".into());
        }
        self.svm.expire_blockhash();
        let mut all_signers = vec![&self.sponsor];
        all_signers.extend_from_slice(signers);
        let message = Message::new(instructions, Some(&self.sponsor.pubkey()));
        let tx = Transaction::new(&all_signers, message, self.svm.latest_blockhash());
        let sig = tx
            .signatures
            .first()
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("tx-{}", self.tx_count));
        let res: TransactionResult = self.svm.send_transaction(tx);
        match res {
            Ok(_) => {
                self.slot += 1;
                self.tx_count += 1;
                let mut clock: Clock = self.svm.get_sysvar();
                clock.slot = self.slot;
                clock.unix_timestamp += 2;
                self.svm.set_sysvar(&clock);
                Ok(sig)
            }
            Err(failed) => Err(format!("{:?}", failed.err)),
        }
    }

    fn initialize(&mut self) -> Result<String, String> {
        let deployer = self.deployer.insecure_clone();
        let accounts = accounts::Initialize {
            config: config_pda(),
            authority: authority_pda(),
            collection: collection_pda(),
            payer: self.sponsor.pubkey(),
            usdc_mint: self.usdc_mint,
            treasury: self.treasury_ata(),
            deployer: deployer.pubkey(),
            program: wikigems_program::ID,
            program_data: program_data_address(),
            mpl_core_program: mpl_core::ID,
            system_program: anchor_lang::system_program::ID,
        };
        let args = InitializeArgs {
            admin: self.admin.pubkey(),
            mint_authority: self.mint_authority.pubkey(),
            collection_name: "WikiGems".into(),
            collection_uri: "http://localhost:4000/collection.json".into(),
            fee_bps: FEE_BPS,
        };
        let instruction = ix(accounts, instruction::Initialize { args });
        self.send(&[instruction], &[&deployer])
    }

    pub fn mint_gem(
        &mut self,
        gem_id: u64,
        title: &str,
        owner_player_id: &str,
        paid: bool,
    ) -> Result<(String, String), String> {
        let owner_kp = self
            .wallets
            .get(owner_player_id)
            .ok_or_else(|| "Unknown wallet".to_string())?
            .insecure_clone();
        let mint_authority = self.mint_authority.insecure_clone();
        let asset = gem_pda(gem_id);

        let mut name = format!("WikiGems: {title}");
        while name.len() > 32 {
            name.pop();
        }
        let uri = format!("http://localhost:4000/g/{gem_id}");

        let mint_ix = ix(
            accounts::MintGem {
                config: config_pda(),
                mint_authority: mint_authority.pubkey(),
                payer: self.sponsor.pubkey(),
                authority: authority_pda(),
                collection: collection_pda(),
                asset,
                owner: owner_kp.pubkey(),
                mpl_core_program: mpl_core::ID,
                system_program: anchor_lang::system_program::ID,
            },
            instruction::MintGem { gem_id, name, uri },
        );

        let sig = if paid {
            let pay_ix = spl_token::instruction::transfer_checked(
                &spl_token::ID,
                &self.ata(owner_kp.pubkey()),
                &self.usdc_mint,
                &self.treasury_ata(),
                &owner_kp.pubkey(),
                &[],
                CLAIM_PRICE_USDC_MINOR,
                USDC_DECIMALS,
            )
            .map_err(|e| e.to_string())?;
            self.send(&[pay_ix, mint_ix], &[&owner_kp, &mint_authority])?
        } else {
            self.send(&[mint_ix], &[&mint_authority])?
        };
        Ok((sig, asset.to_string()))
    }

    pub fn settle_offchain_usdc_sale(
        &mut self,
        buyer_id: &str,
        seller_id: &str,
        price_minor: u64,
    ) -> Result<(String, u64), String> {
        let buyer_kp = self
            .wallets
            .get(buyer_id)
            .ok_or_else(|| "Unknown buyer".to_string())?
            .insecure_clone();
        let seller_pk = self
            .player_pubkey(seller_id)
            .ok_or_else(|| "Unknown seller".to_string())?;

        let fee = ((price_minor as u128 * FEE_BPS as u128) / 10_000u128).max(1) as u64;
        let seller_amount = price_minor.saturating_sub(fee);

        let mut ixs = Vec::new();
        if seller_amount > 0 {
            ixs.push(
                spl_token::instruction::transfer_checked(
                    &spl_token::ID,
                    &self.ata(buyer_kp.pubkey()),
                    &self.usdc_mint,
                    &self.ata(seller_pk),
                    &buyer_kp.pubkey(),
                    &[],
                    seller_amount,
                    USDC_DECIMALS,
                )
                .map_err(|e| e.to_string())?,
            );
        }
        if fee > 0 {
            ixs.push(
                spl_token::instruction::transfer_checked(
                    &spl_token::ID,
                    &self.ata(buyer_kp.pubkey()),
                    &self.usdc_mint,
                    &self.treasury_ata(),
                    &buyer_kp.pubkey(),
                    &[],
                    fee,
                    USDC_DECIMALS,
                )
                .map_err(|e| e.to_string())?,
            );
        }
        let sig = self.send(&ixs, &[&buyer_kp])?;
        Ok((sig, fee))
    }

    pub fn list_onchain(
        &mut self,
        gem_id: u64,
        seller_id: &str,
        price_minor: u64,
    ) -> Result<String, String> {
        let seller = self
            .wallets
            .get(seller_id)
            .ok_or_else(|| "Unknown seller".to_string())?
            .insecure_clone();
        let asset = gem_pda(gem_id);
        let listing = listing_pda(asset);
        let already_listed = self
            .svm
            .get_account(&listing)
            .is_some_and(|a| a.lamports > 0);
        if already_listed {
            let update_ix = ix(
                accounts::UpdateListing {
                    listing,
                    seller: seller.pubkey(),
                },
                instruction::UpdateListing { price: price_minor },
            );
            self.send(&[update_ix], &[&seller])
        } else {
            let list_ix = ix(
                accounts::List {
                    config: config_pda(),
                    collection: collection_pda(),
                    asset,
                    listing,
                    seller: seller.pubkey(),
                    payer: self.sponsor.pubkey(),
                    system_program: anchor_lang::system_program::ID,
                },
                instruction::List { price: price_minor },
            );
            self.send(&[list_ix], &[&seller])
        }
    }

    pub fn cancel_listing_onchain(
        &mut self,
        gem_id: u64,
        seller_id: &str,
    ) -> Result<String, String> {
        let seller = self
            .wallets
            .get(seller_id)
            .ok_or_else(|| "Unknown seller".to_string())?
            .insecure_clone();
        let asset = gem_pda(gem_id);
        let cancel_ix = ix(
            accounts::CancelListing {
                config: config_pda(),
                collection: collection_pda(),
                asset,
                listing: listing_pda(asset),
                closer: seller.pubkey(),
                rent_payer: self.sponsor.pubkey(),
            },
            instruction::CancelListing {},
        );
        self.send(&[cancel_ix], &[&seller])
    }

    pub fn buy_onchain(
        &mut self,
        gem_id: u64,
        buyer_id: &str,
        seller_id: &str,
        expected_price: u64,
    ) -> Result<String, String> {
        let buyer = self
            .wallets
            .get(buyer_id)
            .ok_or_else(|| "Unknown buyer".to_string())?
            .insecure_clone();
        let seller_pk = self
            .player_pubkey(seller_id)
            .ok_or_else(|| "Unknown seller".to_string())?;
        let asset = gem_pda(gem_id);
        let buy_ix = ix(
            accounts::Buy {
                config: config_pda(),
                collection: collection_pda(),
                asset,
                listing: listing_pda(asset),
                seller: seller_pk,
                seller_usdc: self.ata(seller_pk),
                buyer: buyer.pubkey(),
                buyer_usdc: self.ata(buyer.pubkey()),
                treasury: self.treasury_ata(),
                usdc_mint: self.usdc_mint,
                rent_payer: self.sponsor.pubkey(),
                payer: self.sponsor.pubkey(),
                authority: authority_pda(),
                mpl_core_program: mpl_core::ID,
                token_program: spl_token::ID,
                associated_token_program: anchor_spl::associated_token::ID,
                system_program: anchor_lang::system_program::ID,
            },
            instruction::Buy { expected_price },
        );
        self.send(&[buy_ix], &[&buyer])
    }

    pub fn place_bid_onchain(
        &mut self,
        gem_id: u64,
        bidder_id: &str,
        previous_bidder_id: Option<&str>,
        amount: u64,
    ) -> Result<String, String> {
        let bidder = self
            .wallets
            .get(bidder_id)
            .ok_or_else(|| "Unknown bidder".to_string())?
            .insecure_clone();
        let previous = previous_bidder_id.and_then(|id| self.player_pubkey(id));
        let asset = gem_pda(gem_id);
        let bid_ix = ix(
            accounts::PlaceBid {
                config: config_pda(),
                collection: collection_pda(),
                asset,
                bid: bid_pda(asset),
                vault: vault_pda(asset),
                bidder: bidder.pubkey(),
                bidder_usdc: self.ata(bidder.pubkey()),
                previous_bidder: previous,
                previous_bidder_usdc: previous.map(|p| self.ata(p)),
                usdc_mint: self.usdc_mint,
                payer: self.sponsor.pubkey(),
                token_program: spl_token::ID,
                associated_token_program: anchor_spl::associated_token::ID,
                system_program: anchor_lang::system_program::ID,
            },
            instruction::PlaceBid { amount },
        );
        self.send(&[bid_ix], &[&bidder])
    }

    pub fn accept_bid_onchain(
        &mut self,
        gem_id: u64,
        seller_id: &str,
        bidder_id: &str,
        expected_amount: u64,
    ) -> Result<String, String> {
        let seller = self
            .wallets
            .get(seller_id)
            .ok_or_else(|| "Unknown seller".to_string())?
            .insecure_clone();
        let bidder_pk = self
            .player_pubkey(bidder_id)
            .ok_or_else(|| "Unknown bidder".to_string())?;
        let asset = gem_pda(gem_id);
        let accept_ix = ix(
            accounts::AcceptBid {
                config: config_pda(),
                collection: collection_pda(),
                asset,
                bid: bid_pda(asset),
                vault: vault_pda(asset),
                bidder: bidder_pk,
                seller: seller.pubkey(),
                seller_usdc: self.ata(seller.pubkey()),
                treasury: self.treasury_ata(),
                usdc_mint: self.usdc_mint,
                rent_payer: self.sponsor.pubkey(),
                payer: self.sponsor.pubkey(),
                authority: authority_pda(),
                mpl_core_program: mpl_core::ID,
                token_program: spl_token::ID,
                associated_token_program: anchor_spl::associated_token::ID,
                system_program: anchor_lang::system_program::ID,
            },
            instruction::AcceptBid { expected_amount },
        );
        self.send(&[accept_ix], &[&seller])
    }

    pub fn post_notice_onchain(&mut self, gem_id: u64) -> Result<String, String> {
        let admin = self.admin.insecure_clone();
        let asset = gem_pda(gem_id);
        let notice_ix = ix(
            accounts::PostNotice {
                config: config_pda(),
                admin: admin.pubkey(),
                collection: collection_pda(),
                asset,
                notice: notice_pda(asset),
                payer: self.sponsor.pubkey(),
                system_program: anchor_lang::system_program::ID,
            },
            instruction::PostNotice {},
        );
        self.send(&[notice_ix], &[&admin])
    }

    pub fn cancel_notice_onchain(
        &mut self,
        gem_id: u64,
        closer_id: &str,
    ) -> Result<String, String> {
        let closer = self
            .wallets
            .get(closer_id)
            .ok_or_else(|| "Unknown closer".to_string())?
            .insecure_clone();
        let asset = gem_pda(gem_id);
        let cancel_ix = ix(
            accounts::CancelNotice {
                config: config_pda(),
                collection: collection_pda(),
                asset,
                notice: notice_pda(asset),
                closer: closer.pubkey(),
                rent_payer: self.sponsor.pubkey(),
            },
            instruction::CancelNotice {},
        );
        self.send(&[cancel_ix], &[&closer])
    }

    pub fn reclaim_onchain(
        &mut self,
        gem_id: u64,
        owner_id: &str,
        bidder_id: &str,
        expected_amount: u64,
    ) -> Result<String, String> {
        if self.halted {
            return Err("Chain is halted".into());
        }
        // Warp LiteSVM clock forward by 31 days so the 30-day notice & 7-day bid age constraints are truly satisfied on-chain.
        let mut clock: Clock = self.svm.get_sysvar();
        clock.unix_timestamp += 31 * 24 * 60 * 60;
        clock.slot += 1;
        self.svm.set_sysvar(&clock);

        let admin = self.admin.insecure_clone();
        let owner_pk = self
            .player_pubkey(owner_id)
            .ok_or_else(|| "Unknown owner".to_string())?;
        let bidder_pk = self
            .player_pubkey(bidder_id)
            .ok_or_else(|| "Unknown bidder".to_string())?;
        let asset = gem_pda(gem_id);
        let reclaim_ix = ix(
            accounts::Reclaim {
                config: config_pda(),
                admin: admin.pubkey(),
                collection: collection_pda(),
                asset,
                notice: notice_pda(asset),
                bid: bid_pda(asset),
                vault: vault_pda(asset),
                bidder: bidder_pk,
                owner: owner_pk,
                owner_usdc: self.ata(owner_pk),
                usdc_mint: self.usdc_mint,
                notice_rent_payer: self.sponsor.pubkey(),
                bid_rent_payer: self.sponsor.pubkey(),
                payer: self.sponsor.pubkey(),
                authority: authority_pda(),
                mpl_core_program: mpl_core::ID,
                token_program: spl_token::ID,
                associated_token_program: anchor_spl::associated_token::ID,
                system_program: anchor_lang::system_program::ID,
            },
            instruction::Reclaim { expected_amount },
        );
        self.send(&[reclaim_ix], &[&admin])
    }
}
