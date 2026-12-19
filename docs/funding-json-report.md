# `funding.json` Validation & Readiness Report

> **Status:** `funding.json` is **not** committed as an active manifest yet because required fields cannot be verified locally and must not be fabricated or published without maintainer approval.

## Schema Check (FLOSS/Funding `funding.json` v1.0.0)

To publish a valid `funding.json` (used by `fundingjson.org` / FOSS directories), the following fields must be confirmed and verified first:

| Field | Status | Unresolved Requirement |
| --- | --- | --- |
| `version` | Ready | `"v1.0.0"` |
| `entity.type` | Pending | Confirm `"individual"` vs `"organization"` (currently proposed: Anand Kumar Dubey as individual recipient) |
| `entity.role` | Pending | Confirm `"owner"` / `"maintainer"` |
| `entity.name` | Ready (pending approval) | `"Anand Kumar Dubey"` |
| `entity.email` | **Missing** | Verified public contact email approved for funding disclosures |
| `entity.description` | Ready (draft) | Short Apache-2.0 OpenOxide description |
| `entity.webpageUrl.url` | **Missing** | Active, verified project or maintainer website URL |
| `projects[0].guid` | Ready (draft) | `"openoxide"` |
| `projects[0].name` | Ready | `"OpenOxide"` |
| `projects[0].repositoryUrl.url` | Ready | `"https://github.com/ananddub/openoxide"` |
| `projects[0].webpageUrl.url` | **Missing** | Active project webpage / docs URL |
| `projects[0].licenses` | Ready | `["spdx:Apache-2.0"]` |
| `channels` | **Missing** | Verified active GitHub Sponsors / payment channel URL (pending onboarding & approval) |
| `plans` | Draft only | 7 proposed tiers in [FUNDING.md](../FUNDING.md) — require maintainer approval before publication |
| `history` | Empty | No confirmed funding received yet |

## Required Actions Before Publishing `funding.json`

1. Confirm Anand Kumar Dubey's GitHub Sponsors eligibility and complete onboarding (or select another verified funding channel).
2. Confirm a verified public contact email and active project webpage URL.
3. Obtain explicit maintainer approval for tier amounts, benefits, and disclosure text.
4. Validate the completed file against the official `funding.json` JSON schema before publishing.
