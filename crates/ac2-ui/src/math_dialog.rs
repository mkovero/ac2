//! The math trace dialog: A, the operator and B picked by name from the live
//! measurements and stored traces that can be combined, or the operands of an average
//! ticked; the method, phase reference and smoothing where they apply; the name prefilled
//! from the expression. The same dialog edits an existing math trace. Pure data, like the
//! other dialogs ([`crate::forms`]); the daemon does the maths and refuses what it cannot
//! combine, saying why.

use ac2_proto::model::{
    ALIGN_MAX_DELAY_DEFAULT, AlignBand, AverageMethod, MathConfig, MathDomain, MathExpr, MathOp,
    MathReference, MeasConfig, MeasKind, Measurement, Operand, Smoothing, SmoothingFraction,
    SmoothingMode, TraceKind, TraceMeta, TraceOwner, TraceSource,
};
use ac2_proto::units::MeasId;

use crate::forms::{Field, FieldId, Form, FormKind, Value, smoothing_mode_field};

mod align;
pub use align::Pair;

/// Something a math trace can combine.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub operand: Operand,
    /// Its name, as the expression and the math trace's name use it.
    pub name: String,
    /// As the dialog lists it: a stored trace says so.
    pub label: String,
    pub domain: MathDomain,
}

impl Candidate {
    /// Every live transfer, spectrum and RTA measurement (not a math trace: capture one
    /// to use it), then every stored trace of those kinds, in list order — `owner`'s live
    /// curve and traces first: the math trace is made on that measurement.
    pub fn all(
        ms: &[&Measurement],
        traces: &[&TraceMeta],
        owner: Option<TraceOwner>,
    ) -> Vec<Candidate> {
        let mut v = Self::listed(ms, traces);
        if let Some(owner) = owner {
            let mine = |c: &Candidate| match c.operand {
                Operand::Meas { meas } => owner == TraceOwner::Meas { meas },
                Operand::Trace { trace } => traces
                    .iter()
                    .any(|t| t.id == trace && t.edit.owner == owner),
                Operand::Eq { meas, .. } => owner == TraceOwner::Meas { meas },
            };
            // Stable: the list's order within each part.
            v.sort_by_key(|c| !mine(c));
        }
        v
    }

    /// An EQ set: B of `A × B` only (a curve after the set), never A or an average's member.
    pub fn is_eq(&self) -> bool {
        matches!(self.operand, Operand::Eq { .. })
    }

    fn listed(ms: &[&Measurement], traces: &[&TraceMeta]) -> Vec<Candidate> {
        let live = ms.iter().filter_map(|m| {
            let domain = match m.config.kind {
                MeasKind::Transfer { .. } => MathDomain::Transfer,
                MeasKind::Spectrum { .. } => MathDomain::Spectrum,
                MeasKind::Rta { .. } => MathDomain::Rta,
                MeasKind::Spl { .. }
                | MeasKind::Math { .. }
                | MeasKind::Sweep { .. }
                | MeasKind::Dynamics { .. }
                | MeasKind::LevelSteps { .. } => {
                    return None;
                }
            };
            Some(Candidate {
                operand: Operand::Meas { meas: m.id },
                name: m.config.name.clone(),
                label: ac2_scene::math::live_operand_label(&m.config.name),
                domain,
            })
        });
        // An EQ set's curve is offered as the set itself: the daemon evaluates the set on the
        // curve's grid, against what the curve already contains of it (its mark), as the
        // editor's prediction does.
        let stored = traces
            .iter()
            .filter(|t| !matches!(t.kind, TraceKind::Dynamics | TraceKind::LevelSteps))
            .map(|t| Candidate {
                operand: match t.source {
                    TraceSource::Eq { meas, set, .. } => Operand::Eq { meas, set },
                    _ => Operand::Trace { trace: t.id },
                },
                name: t.edit.name.clone(),
                label: ac2_scene::math::stored_operand_label(t, |m| {
                    ms.iter()
                        .find(|x| x.id == m)
                        .map(|x| x.config.name.as_str())
                }),
                domain: match t.kind {
                    TraceKind::Transfer | TraceKind::Sweep | TraceKind::Target => {
                        MathDomain::Transfer
                    }
                    TraceKind::Spectrum { .. } => MathDomain::Spectrum,
                    TraceKind::Rta { .. } => MathDomain::Rta,
                    // Filtered out above: a dynamics or level-steps trace has no curve to
                    // compute with.
                    TraceKind::Dynamics | TraceKind::LevelSteps => MathDomain::Transfer,
                },
            });
        live.chain(stored).collect()
    }
}

/// What the dialog's operator row offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Binary(MathOp),
    /// Two systems aligned in their overlap (`docs/design/alignment.md`).
    Align,
    Average,
}

/// Whether `choice` over traces of `domain` can be smoothed: RTA bands are not, and an
/// alignment's sum is read against its own fit, whose cancellation smoothing would blur.
fn smooths(domain: MathDomain, choice: Choice) -> bool {
    domain != MathDomain::Rta && choice != Choice::Align
}

/// The operators of `domain`, as the row lists them.
fn operators(domain: MathDomain) -> Vec<(&'static str, Choice)> {
    match domain {
        MathDomain::Transfer => vec![
            ("÷  A relative to B", Choice::Binary(MathOp::Divide)),
            ("×  A cascaded with B", Choice::Binary(MathOp::Multiply)),
            (
                "+  sum (as A and B add acoustically)",
                Choice::Binary(MathOp::Add),
            ),
            ("−  complex difference", Choice::Binary(MathOp::Subtract)),
            (
                "↔  aligned: the delay and polarity that make A and B add in their overlap",
                Choice::Align,
            ),
            ("average of several", Choice::Average),
        ],
        MathDomain::Spectrum | MathDomain::Rta => vec![
            ("−  level difference (dB)", Choice::Binary(MathOp::Subtract)),
            ("+  power sum", Choice::Binary(MathOp::Add)),
            (
                "×  through B (a stored transfer function or IR)",
                Choice::Binary(MathOp::Multiply),
            ),
            (
                "÷  B removed (a stored transfer function or IR)",
                Choice::Binary(MathOp::Divide),
            ),
            ("average of several (power)", Choice::Average),
        ],
    }
}

/// An average operand row (index 0: in the average).
const MEMBER: [&str; 2] = ["in the average", "left out"];

/// Average methods of transfer math, as `ac2 math new --method` (index 0: power, its
/// default).
const METHODS: [(&str, AverageMethod); 3] = [
    (
        "power (level over the positions, no cancellation)",
        AverageMethod::Power,
    ),
    (
        "complex (as summed at one point: arrivals cancel)",
        AverageMethod::Complex,
    ),
    (
        "coherence-weighted (cleaner positions count more)",
        AverageMethod::CoherenceWeighted,
    ),
];

/// Smoothing of the result (index 0: none).
const SMOOTHING: [(&str, Option<SmoothingFraction>); 6] = [
    ("off", None),
    ("1/3 octave", Some(SmoothingFraction::Third)),
    ("1/6 octave", Some(SmoothingFraction::Sixth)),
    ("1/12 octave", Some(SmoothingFraction::Twelfth)),
    ("1/24 octave", Some(SmoothingFraction::TwentyFourth)),
    ("1/48 octave", Some(SmoothingFraction::FortyEighth)),
];

/// The dialog's own state beside its fields.
#[derive(Clone, Debug, PartialEq)]
pub struct MathForm {
    pub candidates: Vec<Candidate>,
    /// The math trace being edited; `None` for a new one.
    pub edit: Option<MeasId>,
    /// Where the math trace is listed: the measurement selected when it was made.
    pub owner: TraceOwner,
    /// Where it was listed when the dialog opened.
    pub(crate) was_under: TraceOwner,
    /// The name the dialog last filled in: while the name field still holds it, it follows
    /// the expression.
    auto_name: String,
    /// What a transfer's smoothing takes, also while the dialog is on another kind.
    mode: SmoothingMode,
    /// Where the pairs picked for an alignment overlap: what its band is prefilled from.
    bands: align::Bands,
    /// An edited math trace's phase reference as its rows last had it: what an operator
    /// without the reference's row keeps.
    reference: Option<MathReference>,
    /// The delay an edited math trace's phase refers to when it names no operand's: offered
    /// after theirs.
    fixed: Option<ac2_proto::units::Seconds>,
    /// The band the dialog last prefilled: while the rows still hold it, it follows A and B.
    auto_band: (String, String),
    /// Made from the New measurement chooser's Spatial average row: the average opens in a
    /// pane of its own, as every measurement made there does.
    pub own_pane: bool,
}

/// What the rows currently say.
#[derive(Clone, Debug, PartialEq)]
struct Picks {
    domain: MathDomain,
    a: Option<Operand>,
    choice: Choice,
    b: Option<Operand>,
    /// Operands ticked into an average, in candidate order.
    of: Vec<Operand>,
    method: AverageMethod,
    reference: Option<MathReference>,
    smoothing: Option<SmoothingFraction>,
    /// An alignment's overlap band and max delay, as typed.
    band: (String, String),
    max_delay: String,
    name: String,
}

impl MathForm {
    fn find(&self, o: Operand) -> Option<&Candidate> {
        self.candidates.iter().find(|c| c.operand == o)
    }

    fn name_of(&self, o: Operand) -> String {
        self.find(o).map_or_else(|| "?".into(), |c| c.name.clone())
    }

    fn domain_of(&self, o: Option<Operand>) -> Option<MathDomain> {
        o.and_then(|o| self.find(o)).map(|c| c.domain)
    }

    /// A's choices: every candidate but the EQ sets (a curve goes through a set, not the
    /// other way round).
    fn as_(&self) -> Vec<&Candidate> {
        self.candidates.iter().filter(|c| !c.is_eq()).collect()
    }

    /// B's choices: the other candidates of A's kind; for a level through (or with removed)
    /// a filter, the stored transfer traces, whose magnitude is that filter's gain.
    fn bs(&self, domain: MathDomain, choice: Choice, a: Option<Operand>) -> Vec<&Candidate> {
        let filter = domain != MathDomain::Transfer
            && matches!(choice, Choice::Binary(MathOp::Multiply | MathOp::Divide));
        self.candidates
            .iter()
            .filter(|c| {
                if filter {
                    c.domain == MathDomain::Transfer && matches!(c.operand, Operand::Trace { .. })
                } else {
                    // An alignment sums two systems: an EQ set is none.
                    c.domain == domain
                        && Some(c.operand) != a
                        && !(c.is_eq() && choice == Choice::Align)
                }
            })
            .collect()
    }

    /// An average's rows: the candidates of its kind, as many as an average takes.
    fn members(&self, domain: MathDomain) -> Vec<&Candidate> {
        self.candidates
            .iter()
            .filter(|c| c.domain == domain && !c.is_eq())
            .take(MathConfig::MAX_AVERAGE)
            .collect()
    }
}

impl Form {
    /// The new-math-trace dialog over `candidates`; `first` is preselected as A (the
    /// focused measurement or the selected trace). `None` with fewer than two candidates of
    /// one kind.
    pub fn math(
        candidates: Vec<Candidate>,
        first: Option<Operand>,
        owner: TraceOwner,
    ) -> Option<Form> {
        let pairable = |d: MathDomain| candidates.iter().filter(|c| c.domain == d).count() >= 2;
        let a = first
            .and_then(|o| candidates.iter().find(|c| c.operand == o))
            .filter(|c| pairable(c.domain) && !c.is_eq())
            .or_else(|| candidates.iter().find(|c| pairable(c.domain) && !c.is_eq()))?;
        let b = candidates
            .iter()
            .find(|c| c.domain == a.domain && c.operand != a.operand && !c.is_eq())
            .map(|c| c.operand);
        let picks = Picks {
            domain: a.domain,
            a: Some(a.operand),
            choice: operators(a.domain)[0].1,
            b,
            of: Vec::new(),
            method: AverageMethod::Power,
            reference: None,
            smoothing: None,
            band: Default::default(),
            max_delay: align::default_max_delay(),
            name: String::new(),
        };
        let mut f = Form::new(FormKind::Math, Vec::new());
        f.math = Some(Box::new(MathForm {
            candidates,
            edit: None,
            owner,
            was_under: owner,
            auto_name: String::new(),
            mode: SmoothingMode::MagnitudePhase,
            bands: align::Bands::default(),
            reference: None,
            fixed: None,
            auto_band: Default::default(),
            own_pane: false,
        }));
        f.lay_out(picks, Some(FieldId::OperandA));
        Some(f)
    }

    /// The new-math-trace dialog a row dropped on another opens: `a op b`, listed under
    /// `owner`, the name following the expression. `None` when either is no candidate.
    pub fn math_drop(
        candidates: Vec<Candidate>,
        a: Operand,
        op: MathOp,
        b: Operand,
        owner: TraceOwner,
    ) -> Option<Form> {
        let domain = candidates.iter().find(|c| c.operand == a)?.domain;
        candidates.iter().find(|c| c.operand == b)?;
        let picks = Picks {
            domain,
            a: Some(a),
            choice: Choice::Binary(op),
            b: Some(b),
            of: Vec::new(),
            method: AverageMethod::Power,
            reference: None,
            smoothing: None,
            band: Default::default(),
            max_delay: align::default_max_delay(),
            name: String::new(),
        };
        let mut f = Form::new(FormKind::Math, Vec::new());
        f.math = Some(Box::new(MathForm {
            candidates,
            edit: None,
            owner,
            was_under: owner,
            auto_name: String::new(),
            mode: SmoothingMode::MagnitudePhase,
            bands: align::Bands::default(),
            reference: None,
            fixed: None,
            auto_band: Default::default(),
            own_pane: false,
        }));
        // The operator focused: ←/→ changes the reading, Enter makes the math trace as dropped.
        f.lay_out(picks, Some(FieldId::Operator));
        let p = f.picks()?;
        (p.a == Some(a) && p.b == Some(b) && p.choice == Choice::Binary(op)).then_some(f)
    }

    /// The dialog editing math trace `m`, its rows as configured.
    pub fn edit_math(m: &Measurement, candidates: Vec<Candidate>) -> Result<Form, String> {
        let MeasKind::Math { config } = &m.config.kind else {
            return Err(format!("{} is not a math trace", m.config.name));
        };
        let mut band = Default::default();
        let mut max_delay = align::default_max_delay();
        let (choice, a, b, of, method) = match &config.expr {
            MathExpr::Binary { a, op, b } => (
                Choice::Binary(*op),
                Some(*a),
                Some(*b),
                Vec::new(),
                AverageMethod::Power,
            ),
            MathExpr::Align {
                a,
                b,
                band: aligned,
                max_delay: most,
            } => {
                band = align::band_texts(*aligned);
                max_delay = align::ms_text(*most);
                (
                    Choice::Align,
                    Some(*a),
                    Some(*b),
                    Vec::new(),
                    AverageMethod::Power,
                )
            }
            MathExpr::Average { of, method } => (
                Choice::Average,
                of.first().copied(),
                None,
                of.clone(),
                *method,
            ),
        };
        let picks = Picks {
            domain: config.domain,
            a,
            choice,
            b,
            of,
            method,
            reference: Some(config.reference),
            smoothing: config.smoothing.map(|s| s.fraction),
            band,
            max_delay,
            name: m.config.name.clone(),
        };
        let mut f = Form::new(FormKind::MathEdit, Vec::new());
        f.math = Some(Box::new(MathForm {
            candidates,
            edit: Some(m.id),
            owner: config.owner,
            was_under: config.owner,
            // An edited math trace keeps its name unless the operator types another.
            auto_name: String::new(),
            mode: config
                .smoothing
                .map_or(SmoothingMode::MagnitudePhase, |s| s.mode),
            bands: align::Bands::default(),
            reference: Some(config.reference),
            fixed: match config.reference {
                MathReference::Fixed { delay } => Some(delay),
                MathReference::Operand { .. } => None,
            },
            auto_band: Default::default(),
            own_pane: false,
        }));
        f.lay_out(picks, Some(FieldId::OperandA));
        Ok(f)
    }

    /// Adds the row that says where the edited math trace is listed: under one of `all`, or
    /// Imported.
    pub(crate) fn with_filing(mut self, all: &[&Measurement]) -> Self {
        self.filing = Some(crate::forms::filing::Filing::of(all));
        self.math_changed();
        self
    }

    /// The Spatial average row's dialog: the operator on the average of several, power
    /// method, over `of` (in candidate order, as the rows list them), named `name` until the
    /// operator types another; the result opens in a pane of its own. The first position's
    /// row is focused: ←/→ leaves it out.
    pub fn choose_spatial_average(&mut self, of: &[Operand], name: &str) {
        let Some(mut p) = self.picks() else {
            return;
        };
        if let Some(m) = self.math.as_mut() {
            m.own_pane = true;
        }
        p.domain = MathDomain::Transfer;
        p.choice = Choice::Average;
        p.a = of.first().copied();
        p.b = None;
        p.of = of.to_vec();
        p.method = AverageMethod::Power;
        p.reference = None;
        p.name = name.to_owned();
        let focus = p.a.map(FieldId::Member);
        self.lay_out(p, focus);
    }

    /// What the math rows say now.
    fn picks(&self) -> Option<Picks> {
        let m = self.math.as_ref()?;
        let choice_of = |id: FieldId| -> Option<(usize, usize)> {
            match self.fields.iter().find(|f| f.id == id).map(|f| &f.value) {
                Some(Value::Choice { options, index }) => Some((*index, options.len())),
                _ => None,
            }
        };
        let all: Vec<Operand> = m.as_().iter().map(|c| c.operand).collect();
        let of: Vec<Operand> = self
            .fields
            .iter()
            .filter_map(|f| match (f.id, &f.value) {
                (FieldId::Member(o), Value::Choice { index: 0, .. }) => Some(o),
                _ => None,
            })
            .collect();
        let a = choice_of(FieldId::OperandA)
            .and_then(|(i, _)| all.get(i).copied())
            .or_else(|| of.first().copied());
        // An average's kind is its rows', ticked or not.
        let domain = m
            .domain_of(a)
            .or_else(|| {
                self.fields.iter().find_map(|f| match f.id {
                    FieldId::Member(o) => m.domain_of(Some(o)),
                    _ => None,
                })
            })
            .unwrap_or(MathDomain::Transfer);
        let ops = operators(domain);
        let choice = choice_of(FieldId::Operator)
            .and_then(|(i, _)| ops.get(i).map(|o| o.1))
            .unwrap_or(Choice::Binary(MathOp::Divide));
        let b = choice_of(FieldId::OperandB)
            .and_then(|(i, _)| m.bs(domain, choice, a).get(i).map(|c| c.operand));
        let in_expr: Vec<Operand> = match choice {
            Choice::Binary(_) | Choice::Align => [a, b].into_iter().flatten().collect(),
            Choice::Average => of.clone(),
        };
        let reference = match (choice_of(FieldId::PhaseRef), m.fixed) {
            (Some((i, n)), Some(delay)) if i + 1 == n => Some(MathReference::Fixed { delay }),
            (Some((i, _)), _) => in_expr
                .get(i)
                .map(|o| MathReference::Operand { operand: *o }),
            (None, _) => m.reference,
        };
        Some(Picks {
            domain,
            a,
            choice,
            b,
            of,
            method: choice_of(FieldId::Method)
                .and_then(|(i, _)| METHODS.get(i).map(|m| m.1))
                .unwrap_or(AverageMethod::Power),
            reference,
            smoothing: choice_of(FieldId::Smoothing)
                .and_then(|(i, _)| SMOOTHING.get(i).and_then(|s| s.1)),
            band: (
                self.text(FieldId::AlignFrom).to_owned(),
                self.text(FieldId::AlignTo).to_owned(),
            ),
            max_delay: match self.field(FieldId::MaxDelay) {
                Some(_) => self.text(FieldId::MaxDelay).to_owned(),
                None => align::default_max_delay(),
            },
            name: self.text(FieldId::Name).to_owned(),
        })
    }

    /// Rebuilds the rows from `p`: the operators of A's kind, B among A's kind, the
    /// average's ticks, and only the method, reference and smoothing rows that apply. The
    /// name follows the expression until the operator types one. `focus` keeps that row
    /// focused.
    fn lay_out(&mut self, mut p: Picks, focus: Option<FieldId>) {
        let Some(m) = self.math.take() else {
            return;
        };
        let mut m = *m;
        // A changed to another kind takes that kind.
        let domain = m.domain_of(p.a).unwrap_or(p.domain);
        let ops = operators(domain);
        // Another kind starts at its first operator: ÷ of two transfer functions is not a
        // level with a filter removed.
        if domain != p.domain || !ops.iter().any(|o| o.1 == p.choice) {
            p.choice = ops[0].1;
            p.domain = domain;
        }
        m.mode = self.smoothing_mode().unwrap_or(m.mode);
        let mut fields = Vec::new();
        let entering_average = !self
            .fields
            .iter()
            .any(|f| matches!(f.id, FieldId::Member(_)));
        let op_field = Field::choice(
            FieldId::Operator,
            "Operator",
            &ops.iter().map(|o| o.0).collect::<Vec<_>>(),
            ops.iter().position(|o| o.1 == p.choice).unwrap_or(0),
        );
        match p.choice {
            Choice::Binary(_) | Choice::Align => {
                let all: Vec<&Candidate> = m.as_();
                let ai =
                    p.a.and_then(|a| all.iter().position(|c| c.operand == a))
                        .unwrap_or(0);
                p.a = all.get(ai).map(|c| c.operand);
                fields.push(Field::choice(
                    FieldId::OperandA,
                    "A",
                    &all.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
                    ai,
                ));
                fields.push(op_field);
                let bs = m.bs(domain, p.choice, p.a);
                let bi =
                    p.b.and_then(|b| bs.iter().position(|c| c.operand == b))
                        .unwrap_or(0);
                p.b = bs.get(bi).map(|c| c.operand);
                let mut b = Field::choice(
                    FieldId::OperandB,
                    "B",
                    &bs.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
                    bi,
                );
                if bs.is_empty() {
                    b.hint = if domain != MathDomain::Transfer
                        && matches!(p.choice, Choice::Binary(MathOp::Multiply | MathOp::Divide))
                    {
                        "no stored transfer trace: import an IR or capture a transfer function"
                    } else {
                        "nothing of A's kind to combine with"
                    }
                    .into();
                }
                fields.push(b);
                if p.choice == Choice::Align {
                    m.align_fields(&mut p, &mut fields);
                }
            }
            Choice::Average => {
                fields.push(op_field);
                let members = m.members(domain);
                // An average just chosen takes every position of A's kind; one already
                // shown (or edited) keeps its ticks.
                if entering_average && p.of.is_empty() {
                    p.of = members.iter().map(|c| c.operand).collect();
                }
                for c in &members {
                    let ticked = p.of.contains(&c.operand);
                    fields.push(Field::choice(
                        FieldId::Member(c.operand),
                        c.label.clone(),
                        &MEMBER,
                        usize::from(!ticked),
                    ));
                }
                p.of.retain(|o| members.iter().any(|c| c.operand == *o));
                if p.a.is_none() {
                    p.a = p.of.first().copied();
                }
            }
        }
        let in_expr: Vec<Operand> = match p.choice {
            Choice::Binary(_) | Choice::Align => [p.a, p.b].into_iter().flatten().collect(),
            Choice::Average => p.of.clone(),
        };
        let transfer = domain == MathDomain::Transfer;
        if transfer && p.choice == Choice::Average {
            fields.push(Field::choice(
                FieldId::Method,
                "Method",
                &METHODS.map(|x| x.0),
                METHODS.iter().position(|x| x.1 == p.method).unwrap_or(0),
            ));
        }
        let rereferred = matches!(
            p.choice,
            Choice::Average | Choice::Binary(MathOp::Add | MathOp::Subtract)
        );
        if m.edit.is_some() {
            m.reference = p.reference;
        }
        if transfer && rereferred && !in_expr.is_empty() {
            let mut names: Vec<String> = in_expr
                .iter()
                .map(|o| format!("{}'s delay", m.name_of(*o)))
                .collect();
            names.extend(m.fixed.map(align::ms_text));
            let ri = match p.reference {
                Some(MathReference::Operand { operand }) => {
                    in_expr.iter().position(|o| *o == operand)
                }
                Some(MathReference::Fixed { .. }) => names.len().checked_sub(1),
                None => None,
            }
            .unwrap_or(0);
            let mut f = Field::choice(
                FieldId::PhaseRef,
                "Phase reference",
                &names.iter().map(String::as_str).collect::<Vec<_>>(),
                ri,
            );
            f.hint = "the arrival the result's phase is relative to".into();
            fields.push(f);
        }
        fields.push(if smooths(domain, p.choice) {
            Field::choice(
                FieldId::Smoothing,
                "Smoothing",
                &SMOOTHING.map(|s| s.0),
                SMOOTHING
                    .iter()
                    .position(|s| s.1 == p.smoothing)
                    .unwrap_or(0),
            )
        } else {
            // The one option is `off`, which is also what the row then says.
            Field {
                hint: if p.choice == Choice::Align {
                    "an alignment is not smoothed: it would blur the cancellation"
                } else {
                    "RTA bands are not smoothed"
                }
                .into(),
                ..Field::choice(
                    FieldId::Smoothing,
                    "Smoothing",
                    &SMOOTHING.map(|s| s.0)[..1],
                    0,
                )
            }
        });
        if transfer && smooths(domain, p.choice) {
            fields.push(smoothing_mode_field(m.mode));
        }
        let expr = match p.choice {
            Choice::Binary(op) => p.a.zip(p.b).map(|(a, b)| MathExpr::Binary { a, op, b }),
            Choice::Align => p.a.zip(p.b).map(|(a, b)| MathExpr::Align {
                a,
                b,
                band: AlignBand {
                    lo_hz: ac2_proto::units::Hz(0.0),
                    hi_hz: ac2_proto::units::Hz(0.0),
                },
                max_delay: ALIGN_MAX_DELAY_DEFAULT,
            }),
            Choice::Average => Some(MathExpr::Average {
                of: p.of.clone(),
                method: p.method,
            }),
        };
        let auto = expr
            .as_ref()
            .map(|e| ac2_scene::math::default_name(e, |o| m.name_of(o)))
            .unwrap_or_default();
        let name = if p.name.is_empty() || p.name == m.auto_name {
            m.auto_name = auto.clone();
            auto
        } else {
            p.name.clone()
        };
        fields.push(Field::text(FieldId::Name, "Name", name, ""));
        // A curve after an EQ set is listed with the set ([`Self::math_config`]).
        if let Some(filing) = &self.filing
            && !matches!(p.b, Some(Operand::Eq { .. }))
        {
            fields.push(filing.field(m.owner));
        }
        // Every other row comes and goes with the operator and A's kind: they follow the
        // three that are always there, so a choice shifts none of those.
        fields.sort_by_key(|f| match f.id {
            FieldId::Operator => 0,
            FieldId::Name => 1,
            FieldId::Smoothing => 2,
            FieldId::ListedUnder => 4,
            _ => 3,
        });
        let focus = focus.or_else(|| self.fields.get(self.focus).map(|f| f.id));
        self.fields = fields;
        self.focus = focus
            .and_then(|id| self.fields.iter().position(|f| f.id == id))
            .unwrap_or(0)
            .min(self.fields.len().saturating_sub(1));
        self.math = Some(Box::new(m));
    }

    /// After ←/→: the rows that depend on what changed are laid out again.
    pub(crate) fn math_changed(&mut self) {
        let owner = self.listed_under();
        if let Some(p) = self.picks() {
            if let (Some(m), Some(o)) = (self.math.as_mut(), owner) {
                m.owner = o;
            }
            self.lay_out(p, None);
        }
    }

    /// The `meas.create` / `meas.update` configuration of the math dialog.
    pub(crate) fn math_config(&self) -> Result<MeasConfig, String> {
        let m = self.math.as_ref().ok_or("not a math trace dialog")?;
        let p = self.picks().ok_or("not a math trace dialog")?;
        let a = p.a.or_else(|| p.of.first().copied());
        let domain = m.domain_of(a).ok_or("choose the operands")?;
        let expr = match p.choice {
            Choice::Binary(op) => {
                let (Some(a), Some(b)) = (p.a, p.b) else {
                    return Err(format!(
                        "choose B: another {} to combine with {}",
                        match domain {
                            MathDomain::Transfer => "transfer function",
                            MathDomain::Spectrum => "spectrum",
                            MathDomain::Rta => "RTA",
                        },
                        p.a.map_or_else(|| "A".into(), |a| m.name_of(a))
                    ));
                };
                MathExpr::Binary { a, op, b }
            }
            Choice::Align => {
                let (Some(a), Some(b)) = (p.a, p.b) else {
                    return Err("choose B: the other system to align with A".into());
                };
                let (band, max_delay) = self.align_rows()?;
                MathExpr::Align {
                    a,
                    b,
                    band,
                    max_delay,
                }
            }
            Choice::Average => {
                if p.of.len() < MathConfig::MIN_AVERAGE {
                    return Err(format!(
                        "an average needs at least {} operands: put them in with ←/→",
                        MathConfig::MIN_AVERAGE
                    ));
                }
                MathExpr::Average {
                    of: p.of.clone(),
                    method: if domain == MathDomain::Transfer {
                        p.method
                    } else {
                        AverageMethod::Power
                    },
                }
            }
        };
        // A curve after an EQ set is listed with the set: it goes when the set goes, and
        // the editor ticks it as that set's prediction.
        let owner = match expr {
            MathExpr::Binary {
                b: Operand::Eq { meas, .. },
                ..
            } => TraceOwner::Meas { meas },
            _ => self.listed_under().unwrap_or(m.owner),
        };
        let mut config = MathConfig::of(owner, domain, expr);
        match p.reference {
            Some(MathReference::Operand { operand })
                if !config.expr.operands().contains(&operand) => {}
            Some(r) => config.reference = r,
            None => {}
        }
        config.smoothing = p.smoothing.map(|fraction| Smoothing {
            fraction,
            mode: if domain == MathDomain::Transfer {
                self.smoothing_mode().unwrap_or(m.mode)
            } else {
                SmoothingMode::Magnitude
            },
        });
        let name = p.name.trim();
        if name.is_empty() {
            return Err("type a name".into());
        }
        Ok(MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: name.to_owned(),
            kind: MeasKind::Math { config },
            stimulus: None,
        })
    }

    /// The math trace this dialog edits, if it edits one.
    pub fn math_edit(&self) -> Option<MeasId> {
        self.math.as_ref().and_then(|m| m.edit)
    }

    /// Picks candidate `o` in operand row `id` (tests).
    pub fn pick_operand(&mut self, id: FieldId, o: Operand) -> bool {
        let Some(m) = self.math.as_ref() else {
            return false;
        };
        let Some(p) = self.picks() else {
            return false;
        };
        let list: Vec<Operand> = match id {
            FieldId::OperandB => m
                .bs(p.domain, p.choice, p.a)
                .iter()
                .map(|c| c.operand)
                .collect(),
            _ => m.as_().iter().map(|c| c.operand).collect(),
        };
        let Some(i) = list.iter().position(|x| *x == o) else {
            return false;
        };
        if let Some(Value::Choice { index, .. }) = self
            .fields
            .iter_mut()
            .find(|f| f.id == id)
            .map(|f| &mut f.value)
        {
            *index = i;
            self.math_changed();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests;
