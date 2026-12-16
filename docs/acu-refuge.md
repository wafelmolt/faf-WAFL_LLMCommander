# ACU refuge and zone safety (0.4 draft)

Root of the sub-project: issue #114 ("Great Plan"). Status: draft, step 1 of 3.

## Goal
A besieged ACU must not retreat to the base it is already in. It retreats to the nearest allied base or allied point of
interest (POI) that is safe enough, and clearly safer than where it stands.

## Zone safety (`bridge/src/safety.rs`)
Pure, deterministic, tested off game. Per threat class (land, air, naval):

    enemy_c = now_c + 0.5 * incoming_c
    hold_c  = mobile_c + defense_c * (1 + 0.5 * wall_ratio) + 0.5 * shield * enemy_c / enemy_total
    safety  = min_c hold_c / enemy_c          (no enemy: 10)

The weakest class decides, so ground turrets do not make a place safe against bombers. Walls multiply defenders'
staying power (DarkLegacy boosts building HP). Constants are starting values, to calibrate from `audit_trace`.

## Refuge choice
`choose_refuge`: keep the previous refuge while ratio >= 1.1 (hysteresis, no timer); else the nearest in travel time
among candidates with ratio >= 1.5 and > 1.25x the current place; else the least bad one clearly better; else stay.

## One POI registry
Reuse `vtarget.rs`: enemy side = target, ally side = defense priority. The same safety function serves ACUs, group
retreats (destination is currently the start base) and the LLM prompt.

## ACU movement reasons (whitelist, later step)
1. navigation between POIs, 2. front-line supply (SupplyNetwork), 3. attack toward an enemy group, 4. retreat to a safe POI.
Build/repair/upgrade are micro and out of LLMC scope (Travel only).

## Steps
1. (this PR) design + `safety.rs`, not wired.
2. Sim reports defenses by type, shields, walls per place; bridge publishes `refuge` per ACU; Coop Patch reads it, falls back to the closest base.
3. Movement whitelist in the `M28Orders` graph; remaining #114 functions (priorities, rewards).
