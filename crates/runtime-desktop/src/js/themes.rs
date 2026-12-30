//! Keep both plugin API objects available for capability checks on desktop.

use rquickjs::{
   Ctx,
   Exception,
   Function,
   Object,
};

fn unavailable<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Object<'js>> {
   let api = Object::new(ctx.clone())?;
   api.set("supported", Function::new(ctx.clone(), || false)?)?;
   api.set("list", Function::new(ctx.clone(), Vec::<String>::new)?)?;
   api.set("clear", Function::new(ctx.clone(), || ())?)?;
   Ok(api)
}

pub fn fonts<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Object<'js>> {
   let fonts = unavailable(ctx)?;
   fonts.set(
      "set",
      Function::new(ctx.clone(), |ctx: Ctx<'js>| -> rquickjs::Result<()> {
         Err(Exception::throw_message(
            &ctx,
            "font overrides are unsupported on this build",
         ))
      })?,
   )?;
   Ok(fonts)
}

pub fn object<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Object<'js>> {
   let themes = unavailable(ctx)?;
   for name in ["apply", "params", "setParam"] {
      themes.set(
         name,
         Function::new(ctx.clone(), |ctx: Ctx<'js>| -> rquickjs::Result<()> {
            Err(Exception::throw_message(
               &ctx,
               "themes are unsupported on this build",
            ))
         })?,
      )?;
   }
   themes.set("setCss", Function::new(ctx.clone(), || false)?)?;
   themes.set("reload", Function::new(ctx.clone(), || false)?)?;
   themes.set("quickCss", Function::new(ctx.clone(), String::new)?)?;
   themes.set(
      "openThemesDir",
      Function::new(ctx.clone(), crate::open_themes_folder)?,
   )?;
   Ok(themes)
}

#[cfg(test)]
mod tests {
   #[test]
   fn plugins_can_probe_appearance_without_overriding_discord() {
      let runtime = rquickjs::Runtime::new().unwrap();
      let context = rquickjs::Context::full(&runtime).unwrap();
      context.with(|ctx| {
         ctx.globals()
            .set("themes", super::object(&ctx).unwrap())
            .unwrap();
         ctx.globals()
            .set("fonts", super::fonts(&ctx).unwrap())
            .unwrap();
         assert!(
            ctx.eval::<bool, _>(
               r#"
            const refused = change => {
               try { change() } catch (e) { return /unsupported/.test(e.message) }
               return false
            }
            themes.clear()
            fonts.clear()
            !themes.supported() && !fonts.supported() &&
            themes.list().length === 0 && fonts.list().length === 0 &&
            themes.quickCss() === "" && !themes.reload() && !themes.setCss("abc") &&
            typeof themes.openThemesDir === "function" &&
            refused(() => themes.apply("example")) && refused(() => fonts.set({main:"abc"}))
         "#
            )
            .unwrap()
         );
      });
   }
}
