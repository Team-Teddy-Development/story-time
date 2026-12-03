# ADR 0002: Inspect admission prerequisites without granting access

Status: Superseded by ST-230. The deployment-specific admission preflight tool this ADR added
was removed from Story Time, because it checked one maintainer's own cluster and has no use to
anyone else who clones the repository. A deployment that needs such a check keeps it beside its
own deployment configuration.

## Context

Onboarding Story Time to an external admission service needed a read-only check that the
deployed service's prerequisites were in place. Repository configuration alone cannot create a
signed admission or prove that the deployed panel reads its persistent registry.

A repeatable operational check must keep credentials outside its output and distinguish a missing
deployment from a failed API request. New executable implementation must use Rust.

## Decision

Add a read-only Rust CLI and stdio MCP bound to a fixed cluster context and namespace. Discover
deployment metadata before reading the selected workloads. Project only replica counts and
allowlisted literal environment values. Reject caller-selected commands and targets. Never resolve
Secrets, private authority configuration, tokens, or signing keys.

The tool does not grant admission, authorize source access, change registry state, deploy a
service, or log in as the owner.

## Consequences

A passing preflight is not authorization or a production-health certificate. Because the tool
hard-bound one deployment's targets, it was not reusable, which led to its removal (ST-230).
