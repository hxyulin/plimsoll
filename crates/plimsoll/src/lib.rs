//! Deterministic device models for firmware verification.
//!
//! Each model consumes explicit bus transactions and external inputs. Device behavior
//! is independent of the instruction interpreter, compiler and driver under test.

pub mod stm32h723;
