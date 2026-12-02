---
type: project
status: active
owner: "[[Maria Ionescu]]"
start: 2026-10-05
deadline: 2027-01-15
budget_eur: 12000
tags:
  - project
  - work/atlas
aliases:
  - Atlas
---
# Project Atlas

Move the customer billing reports from the old spreadsheet pipeline to the new data
warehouse.

## Goals
- Monthly invoices are generated from the warehouse, not from spreadsheets
- Every report loads in under 5 seconds

## People
- Owner: [[Maria Ionescu]]
- Data engineering: [[Tomas Berg]]
- Finance contact: [[Priya Nair]]

## Tasks
- [x] Inventory the existing reports 📅 2026-10-20
- [x] Draft the warehouse schema 📅 2026-11-06
- [ ] Backfill the 2025 invoices 📅 2026-12-11
- [ ] Get finance sign-off on the report totals 📅 2027-01-08
- [ ] Switch off the spreadsheet pipeline 📅 2027-01-15

## Log
- 2026-11-24: Weekly sync, see [[2026-11-24 Atlas Weekly Sync]]. The backfill is blocked
  until we get read access to the 2025 archive.
