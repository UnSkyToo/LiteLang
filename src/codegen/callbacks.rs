//! Function values carry the code pointer and a nullable borrowed environment.
//! The environment parameter follows any result/error destinations and precedes
//! ordinary parameters. Only address-taken functions need this extra argument.
use super::*;

impl Emitter<'_, '_> {
    pub(super) fn function_value(&mut self, dst: &Slot, key: &str) -> IrResult<()> {
        if self.module.functions.get(key).is_none_or(|f| f.external) {
            return Err(format!("missing concrete callback {}", display_name(key)));
        }
        let captures = self.module.callbacks[key];
        let env = if captures.is_empty() {
            "null".to_owned()
        } else {
            // Entry-block storage is reused on each iteration. No callback
            // outlives the call receiving it. Captures retain their original
            // owner (and GC root, if any), even on a throwing return.
            let env = self.alloca(&format!("[{} x ptr]", captures.len()));
            for (i, capture) in captures.iter().enumerate() {
                let local = self
                    .frame
                    .locals
                    .iter()
                    .rev()
                    .find(|local| local.name.span == capture.definition)
                    .ok_or_else(|| format!("missing capture {}", capture.name.text))?;
                if local.slot.ty != capture.ty {
                    return Err(format!("invalid capture type for {}", capture.name.text));
                }
                let addr = local.slot.addr.clone();
                let field = self.result(format!("getelementptr ptr, ptr {env}, i32 {i}"));
                self.line(format!("store ptr {addr}, ptr {field}"));
            }
            env
        };
        let pair = self.result(format!(
            "insertvalue %Callback {{ ptr @F.{key}, ptr null }}, ptr {env}, 1"
        ));
        self.store(dst, &pair);
        Ok(())
    }

    pub(super) fn bind_environment(&mut self, captures: &[Capture]) {
        for (i, capture) in captures.iter().enumerate() {
            let field = self.result(format!("getelementptr ptr, ptr %env, i32 {i}"));
            let addr = self.result(format!("load ptr, ptr {field}"));
            self.frame.locals.push(Local {
                name: capture.name.clone(),
                slot: Slot {
                    ty: capture.ty.clone(),
                    addr,
                },
                element: false,
            });
        }
    }

    pub(super) fn indirect_call(
        &mut self,
        callee: &Expr,
        args: &[Arg],
        dst: &Slot,
        error: Option<&Slot>,
    ) -> IrResult<String> {
        // Evaluate the callee exactly once, before any argument. Preserve
        // both halves even when evaluating an argument calls another function.
        let callback = self.place(callee)?;
        let Ty::Function(sig) = &callback.ty else {
            return Err(format!("invalid callback at byte {}", callee.span.start));
        };
        if sig.ret != dst.ty || sig.throws.as_ref() != error.map(|s| &s.ty) {
            return Err(format!(
                "invalid callback result at byte {}",
                callee.span.start
            ));
        }
        let pair = self.load(&callback);
        let code = self.result(format!("extractvalue %Callback {pair}, 0"));
        let env = self.result(format!("extractvalue %Callback {pair}, 1"));
        let mut params = Self::result_params(dst, error);
        params.push(format!("ptr {env}"));
        self.call_arguments(&mut params, args, sig.params.iter().map(|(m, t)| (*m, t)))?;
        Ok(format!("{code}({})", params.join(", ")))
    }
}
