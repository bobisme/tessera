//! Put two finished modules into one, so that one program can call both.
use super::{
    storage::{Contract, Contracts},
    *,
};
use std::collections::BTreeMap;

/// Add the functions of `second` to `first`, whose own keep their numbers. The
/// result has the number of every function of `second`. An external function that
/// both declare is one function afterwards.
///
/// Nothing but numbers changes. The verifier has to accept the result, as it
/// has to accept any module.
pub(crate) fn join(
    first: (&mut Module, &mut Contracts),
    second: (Module, Contracts),
) -> Result<Vec<FunctionId>, Error> {
    join_known(first, second, &BTreeMap::new())
}

/// [`join`], where some functions of `second` are `known`: they are functions of
/// `first`, which may have only declared them. So modules can call each other.
pub(crate) fn join_known(
    (first, contracts): (&mut Module, &mut Contracts),
    (second, others): (Module, Contracts),
    known: &BTreeMap<FunctionId, FunctionId>,
) -> Result<Vec<FunctionId>, Error> {
    let numbers = Numbers::new(first, &second);
    let mut functions = Vec::with_capacity(second.functions.len());
    for (index, function) in second.functions.iter().enumerate() {
        if let Some(&id) = known.get(&FunctionId(index)) {
            let own = &first.functions[id.0];
            if own.signature != function.signature || own.body.is_some() && function.body.is_some()
            {
                let why = "two modules disagree about a function of both";
                return Err(Location::function(id).error(Problem::Internal(why)));
            }
            functions.push(id);
            continue;
        }
        let same = (first.functions.iter())
            .position(|known| known.name == function.name)
            .filter(|&at| {
                let known = &first.functions[at];
                known.body.is_none() && function.body.is_none()
            });
        functions.push(match same {
            Some(at) if first.functions[at].signature == function.signature => FunctionId(at),
            Some(at) => {
                return Err(Location::default().error(Problem::DuplicateFunction(FunctionId(at))));
            }
            None => {
                let mut name = function.name.clone();
                // Only messages show the name of a function with a body.
                while function.body.is_some() && first.functions.iter().any(|f| f.name == name) {
                    name.push('\'');
                }
                first.declare(name, function.signature.clone())?
            }
        });
    }

    for group in &second.recursive {
        let moved = group.iter().map(|id| functions[id.0]).collect();
        first.recursive.push(moved);
    }
    // Without them, no site of the first module moves. So joining one function
    // after the other costs no more than all of them together.
    let moves = second.common_sites > 0;
    let mut sites = std::mem::take(&mut first.failure_sites);
    let [mut named, mut own] = if moves {
        let own = sites.split_off(first.common_sites);
        [sites.split_off(first.own_sites()), own]
    } else {
        Default::default()
    };
    let own_sites = second.own_sites();
    let mut added = second.failure_sites;
    for site in &mut added {
        site.origin = site.origin.map(|origin| numbers.origin(origin));
    }
    let mut rest = added.split_off(second.common_sites);
    let mut added_named = added.split_off(own_sites);
    sites.append(&mut added);
    sites.append(&mut named);
    sites.append(&mut added_named);
    sites.append(&mut own);
    sites.append(&mut rest);
    first.failure_sites = sites;
    first.common_sites += second.common_sites;
    first.named_sites += second.named_sites;
    first.origins.extend(second.origins);
    first.wide_failures |= second.wide_failures;
    first.shared_rows |= second.shared_rows;
    first.boxed_members |= second.boxed_members;
    if moves {
        let clauses = std::mem::take(&mut first.clauses).into_iter();
        first.clauses = clauses
            .map(|(site, clauses)| (numbers.first(site), clauses))
            .collect();
        for body in first.functions.iter_mut().filter_map(|f| f.body.as_mut()) {
            renumber(body, |site| numbers.first(site), |origin| origin);
        }
    }
    let clauses = second.clauses.into_iter();
    first
        .clauses
        .extend(clauses.map(|(site, clauses)| (numbers.second(site), clauses)));
    for (function, &id) in second.functions.into_iter().zip(&functions) {
        let Some(mut body) = function.body else {
            continue;
        };
        copy::rename(&mut body, |id| functions[id.0]);
        renumber(
            &mut body,
            |site| numbers.second(site),
            |origin| numbers.origin(origin),
        );
        first.functions[id.0].body = Some(body);
    }
    for (id, contract) in others {
        let id = functions[id.0];
        let known: Option<Contract> = contracts.insert(id, contract.clone());
        if known.is_some_and(|known| known != contract) {
            return Err(Location::function(id).error(Problem::Internal(
                "two modules disagree about an external function",
            )));
        }
    }
    Ok(functions)
}

/// Turn sites into named ones (see [`SiteShift`]), each kind in its old order.
/// A call must rename to a range of one kind, and from what its callee still
/// returns. The verifier checks both.
pub(crate) fn name_sites(module: &mut Module, named: impl Fn(SiteId) -> bool) {
    let common = module.common_sites;
    let count = module.failure_sites.len();
    let named: Vec<_> = (0..count)
        .map(|at| at >= common && named(SiteId(at)))
        .collect();
    let more = named.iter().filter(|&&named| named).count();
    let mut next = [common + more, common];
    let places: Vec<_> = (named.iter().enumerate())
        .map(|(at, &named)| {
            if at < common {
                return SiteId(at);
            }
            let place = &mut next[usize::from(named)];
            *place += 1;
            SiteId(*place - 1)
        })
        .collect();
    let sites = std::mem::take(&mut module.failure_sites).into_iter();
    let mut sites: Vec<_> = places.iter().copied().zip(sites).collect();
    sites.sort_by_key(|(place, _)| *place);
    module.failure_sites = sites.into_iter().map(|(_, site)| site).collect();
    let clauses = std::mem::take(&mut module.clauses).into_iter();
    module.clauses = clauses.map(|(site, all)| (places[site.0], all)).collect();
    for body in module.functions.iter_mut().filter_map(|f| f.body.as_mut()) {
        renumber(body, |site| places[site.0], |origin| origin);
    }
    module.common_sites += more;
    module.named_sites += more;
}

/// Where the sites and origins of the two modules go. The three kinds of sites
/// (see [`SiteShift`]) stay apart, those of the first module in front in each,
/// and keep their order, because a call renames a range of one kind to a range
/// of one kind.
struct Numbers {
    /// By module: where its own sites end, and where its common ones do.
    ends: [[usize; 2]; 2],
    first_sites: usize,
    first_origins: usize,
}

impl Numbers {
    fn new(first: &Module, second: &Module) -> Self {
        Self {
            ends: [first, second].map(|module| [module.own_sites(), module.common_sites]),
            first_sites: first.failure_sites.len(),
            first_origins: first.origins.len(),
        }
    }

    fn first(&self, site: SiteId) -> SiteId {
        let [[own, common], [other_own, other_common]] = self.ends;
        let before = match site.0 {
            at if at < own => 0,
            at if at < common => other_own,
            _ => other_common,
        };
        SiteId(site.0 + before)
    }

    fn second(&self, site: SiteId) -> SiteId {
        let [[other_own, other_common], [own, common]] = self.ends;
        let before = match site.0 {
            at if at < own => other_own,
            at if at < common => other_common,
            _ => self.first_sites,
        };
        SiteId(site.0 + before)
    }

    fn origin(&self, origin: OriginId) -> OriginId {
        OriginId(origin.0 + self.first_origins)
    }
}

fn renumber(
    body: &mut Body,
    site: impl Fn(SiteId) -> SiteId,
    origin: impl Fn(OriginId) -> OriginId,
) {
    let place = |metadata: &mut Metadata| metadata.origin = metadata.origin.map(&origin);
    for block in &mut body.blocks {
        place(&mut block.metadata);
        for instruction in &mut block.instructions {
            place(&mut instruction.metadata);
        }
        let Some(exit) = &mut block.exit else {
            continue;
        };
        place(&mut exit.metadata);
        match &mut exit.term {
            Terminator::Fail { site: at, .. }
            | Terminator::FailLanes { site: at, .. }
            | Terminator::Unwind { site: at, .. } => *at = site(*at),
            Terminator::TryCall { sites, .. } => {
                if let Some(shift) = sites {
                    shift.from = site(shift.from);
                    shift.to = site(shift.to);
                }
            }
            Terminator::Jump(_)
            | Terminator::Branch(..)
            | Terminator::Return(_)
            | Terminator::Resume => {}
        }
    }
}
