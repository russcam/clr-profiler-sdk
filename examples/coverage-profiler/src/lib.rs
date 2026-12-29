// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Method-entry and branch coverage for RuntimeFixture, using its managed counters as
//! probes. Only public SDK APIs are used.
use clr_profiler::{
    Error, Result,
    il::{
        ControlFlow, Instruction, Label, MethodEditor, MethodSignature, Opcode, Probe, Signature,
        Token, decode_instructions,
    },
    prelude::*,
};
struct Coverage;

/// An instruction that sends control one of several ways, and the numbers of its edges:
/// the way on to the next instruction first, then the target of a branch or each case
/// of a switch.
struct Site {
    /// The position of the instruction among the instructions of the original body.
    index: usize,
    edges: std::ops::Range<i32>,
}

/// Count every way out of every conditional branch and switch of the body.
///
/// A probe cannot go on an edge, only between instructions, so each edge gets a place
/// of its own right after the instruction that it leaves:
///
/// ```text
///     brtrue target               brtrue taken
/// next:                           <probe 0>
///                                 br next
///                             taken:
///                                 <probe 1>
///                                 br target
///                             next:
/// ```
///
/// The code is inserted after the instruction, so it joins the exception regions that
/// the instruction is in, and a branch from there goes wherever the instruction could
/// go. The labels of the body stay with their instructions, so `next` and `target` are
/// reached by everything that reached them before, without a count.
fn probe_edges(
    editor: &mut MethodEditor,
    hit_edge: Token,
    signature: &MethodSignature,
) -> Result<Vec<Site>> {
    let labels: Vec<Label> = editor.labels().collect();
    let mut sites = Vec::new();
    let mut edge = 0;
    for (index, (at, next)) in labels.iter().zip(&labels[1..]).enumerate() {
        let conditional = editor
            .instruction(*at)
            .is_some_and(|instruction| instruction.opcode.control_flow == ControlFlow::CondBranch);
        let switch = editor.switch_targets(*at).map(<[Label]>::to_vec);
        let targets = match (&switch, editor.branch_target(*at)) {
            (Some(cases), _) => cases.clone(),
            (None, Some(target)) if conditional => vec![target],
            _ => continue,
        };
        let first = edge;
        // HitEdge takes the number of the edge and returns nothing, which the builder
        // checks against the signature. The count is followed by a branch to where the
        // edge goes, and the answer is where the count starts and where that branch is.
        let mut count = |editor: &mut MethodEditor, after: Label, to: Label| {
            let probe = Probe::builder()
                .instruction(Instruction::load_int32(edge))?
                .call(Instruction::call(hit_edge), signature)?
                .build()?;
            edge += 1;
            let counted = editor.insert_probe_after(after, &probe)?;
            let branch =
                editor.insert_branch_after(counted[counted.len() - 1], Opcode::BR_S, to)?;
            Ok::<_, Error>((counted[0], branch))
        };
        // The way on, and a branch over the code for the other ways.
        let (_, mut end) = count(editor, *at, *next)?;
        for (case, target) in targets.into_iter().enumerate() {
            let (landing, branch) = count(editor, end, target)?;
            end = branch;
            if switch.is_some() {
                editor.set_switch_target(*at, case, landing)?;
            } else {
                editor.set_branch_target(*at, landing)?;
            }
        }
        sites.push(Site {
            index,
            edges: first..edge,
        });
    }
    Ok(sites)
}

impl Profiler for Coverage {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::JIT_COMPILATION | EventMask::DISABLE_INLINING)?;
        Ok(Self)
    }
    fn jit_compilation_started(&self, ctx: &JitContext<'_>, _: JitCompilationStarted) -> Result {
        let Ok(method) = ctx.method() else {
            return Ok(());
        };
        if method.type_name.as_str() != "RuntimeFixture.Program"
            || method.name.as_str() != "CoverageWork"
        {
            return Ok(());
        }
        let metadata = ctx.metadata()?;
        let probe = metadata
            .find_method("RuntimeFixture.Program", "Hit")?
            .ok_or(Error::InvalidInput("the fixture has no Hit probe"))?;
        let Signature::Method(hit) = Signature::parse(&probe.signature)? else {
            return Err(Error::InvalidInput("Hit has no method signature"));
        };
        let edge_probe = metadata
            .find_method("RuntimeFixture.Program", "HitEdge")?
            .ok_or(Error::InvalidInput("the fixture has no HitEdge probe"))?;
        let Signature::Method(hit_edge) = Signature::parse(&edge_probe.signature)? else {
            return Err(Error::InvalidInput("HitEdge has no method signature"));
        };
        Signature::parse(&method.signature)?;
        let class = metadata
            .find_type("RuntimeFixture.Program")?
            .ok_or(Error::InvalidInput("the fixture has no Program type"))?;
        let methods = metadata.methods(class)?;
        if !methods.iter().any(|m| m.token == probe.token) {
            return Err(Error::InvalidInput("the probe is not a method of Program"));
        }
        // A name the module does not define is an ordinary outcome, not an error.
        println!(
            "SDK_COVERAGE_LOOKUPS missing_type={:?} missing_method={:?} method_of_missing_type={:?}",
            metadata.find_type("RuntimeFixture.Missing")?,
            metadata
                .find_method("RuntimeFixture.Program", "Missing")?
                .map(|m| m.token),
            metadata
                .find_method("RuntimeFixture.Missing", "Hit")?
                .map(|m| m.token),
        );
        // SAFETY: the parent and signature were resolved in the current live module.
        let reference = unsafe { metadata.define_member_ref(class, "Hit", &probe.signature) }?;
        let string = metadata.define_user_string("clr-profiler-sdk coverage")?;
        let bytes = ctx.il_body()?;
        let mut editor = MethodEditor::parse(&bytes)?;
        let labels: Vec<_> = editor.labels().collect();
        // Both ways out of every conditional branch, and every case of every switch.
        let sites = probe_edges(&mut editor, edge_probe.token, &hit_edge)?;
        // Exercise relocation with a larger interior block. Nops do not alter stack
        // or control-flow semantics. They are for this validation example only.
        editor.insert_before(labels[labels.len() / 2], vec![Instruction::nop(); 200])?;
        // A probe is checked against the signature of what it calls: this fails unless
        // Hit takes nothing from the stack and leaves nothing on it.
        let hit = Probe::builder()
            .call(Instruction::call(reference), &hit)?
            .build()?;
        editor.insert_probe_before(labels[0], &hit)?;
        let body = editor.emit()?;
        // SAFETY: each probe is built from the signature of the method that it calls,
        // which the member reference was defined with and the method token names in
        // this module, so the editor keeps the stack balanced and bounded. The code on
        // an edge is in the exception regions of the branch that it follows and goes
        // where that branch went, with the stack as the branch left it. Existing
        // locals/tokens/prefixes/branches/EH regions are preserved by the editor.
        unsafe { ctx.set_il(&body) }?;
        // The instructions of the original body are in the order of the editor's labels.
        let original = decode_instructions(&bytes)?;
        for site in &sites {
            let decoded = &original[site.index];
            println!(
                "SDK_COVERAGE_SITE offset=0x{:04x} opcode={} edges={}..{}",
                decoded.offset, decoded.instruction.opcode.name, site.edges.start, site.edges.end
            );
        }
        println!(
            "SDK_COVERAGE_INSTRUMENTED methods={} string={string:x} sites={} edges={}",
            methods.len(),
            sites.len(),
            sites.last().map_or(0, |site| site.edges.end)
        );
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!("SDK_SHUTDOWN");
        Ok(())
    }
}
export_profiler!(Coverage, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");

#[cfg(test)]
mod tests {
    use super::*;

    const HIT_EDGE: Token = Token::from_raw(0x0600_0002);

    /// The body with its edges probed, and the sites.
    fn probed(original: &[u8]) -> (MethodEditor, Vec<Site>) {
        // static void HitEdge(int32)
        let Signature::Method(signature) = Signature::parse(&[0x00, 0x01, 0x01, 0x08]).unwrap()
        else {
            unreachable!()
        };
        let mut editor = MethodEditor::parse(original).unwrap();
        let sites = probe_edges(&mut editor, HIT_EDGE, &signature).unwrap();
        (editor, sites)
    }

    #[test]
    fn each_way_out_of_a_conditional_branch_is_counted_once() {
        // ldarg.0; brtrue.s to the ret; nop; ret
        let (editor, sites) = probed(&[(5 << 2) | 2, 0x02, 0x2d, 0x01, 0x00, 0x2a]);
        assert_eq!(sites.len(), 1);
        assert_eq!((sites[0].index, sites[0].edges.clone()), (1, 0..2));
        let call = [0x28, 0x02, 0x00, 0x00, 0x06];
        let mut expected = vec![0x02, 0x2d, 0x08]; // ldarg.0; brtrue.s to the second count
        expected.push(0x16); // ldc.i4.0
        expected.extend(call);
        expected.extend([0x2b, 0x08]); // br.s to the nop
        expected.push(0x17); // ldc.i4.1
        expected.extend(call);
        expected.extend([0x2b, 0x01]); // br.s to the ret
        expected.extend([0x00, 0x2a]); // nop; ret
        // The number of the edge is one more value than the tiny header allowed for.
        assert_eq!(editor.max_stack(), 9);
        assert_eq!(editor.emit().unwrap()[12..], expected);
    }

    #[test]
    fn each_case_of_a_switch_is_an_edge_of_its_own() {
        // ldarg.0; switch with two cases, both to the ret; nop; ret
        let switch = [0x45, 2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0];
        let mut original = vec![(16 << 2) | 2, 0x02];
        original.extend(switch);
        original.extend([0x00, 0x2a]);
        let labels: Vec<Label> = MethodEditor::parse(&original).unwrap().labels().collect();
        let (editor, sites) = probed(&original);
        assert_eq!(sites.len(), 1);
        assert_eq!((sites[0].index, sites[0].edges.clone()), (1, 0..3));
        // Each case goes to a count of its own, which goes on to the ret.
        let cases = editor.switch_targets(labels[1]).unwrap();
        assert_ne!(cases[0], cases[1]);
        let after: Vec<Label> = editor.labels().collect();
        for (case, edge) in cases.iter().zip([1, 2]) {
            let at = after.iter().position(|label| label == case).unwrap();
            assert_eq!(
                editor.instruction(*case),
                Some(&Instruction::load_int32(edge))
            );
            assert_eq!(editor.branch_target(after[at + 2]), Some(labels[3]));
        }
        // The way on is counted first, and goes on to the nop.
        assert_eq!(
            editor.instruction(after[2]),
            Some(&Instruction::load_int32(0))
        );
        assert_eq!(editor.branch_target(after[4]), Some(labels[2]));
        // Nothing else goes to the ret, and the nop is reached as before and from its count.
        assert_eq!(editor.incoming(labels[3]).len(), 2);
        assert_eq!(editor.incoming(labels[2]), [after[4]]);
    }

    #[test]
    fn a_body_that_goes_one_way_has_no_edges() {
        // br.s to the ret; nop; ret, and a leave is no condition either.
        for opcode in [0x2b, 0xde] {
            let original = [(4 << 2) | 2, opcode, 0x01, 0x00, 0x2a];
            let (editor, sites) = probed(&original);
            assert!(sites.is_empty());
            assert_eq!(editor.emit().unwrap(), original);
        }
    }
}
