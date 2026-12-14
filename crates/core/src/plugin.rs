use std::path::{Path, PathBuf};

/// Set in every session to the path of the tutorial helper, so a script can import it.
pub const HELPER_ENV: &str = "PINNED_TUTORIAL_HELPER";

const MANIFEST: &str = include_str!("../../../plugin/.claude-plugin/plugin.json");
const SKILL: &str = include_str!("../../../plugin/skills/tutorial-video/SKILL.md");
const HELPER: &str = include_str!("../../../plugin/skills/tutorial-video/tutorial.mjs");
const BRO: &str = include_str!("../../../plugin/skills/bro/SKILL.md");
const UPSTASH_BOX: &str = include_str!("../../../plugin/skills/upstash-box/SKILL.md");
const PROPOSTA: &str = include_str!("../../../plugin/skills/proposta-blueprint/SKILL.md");
const PROPOSTA_TEMPLATE: &str = include_str!("../../../plugin/skills/proposta-blueprint/template.html");
const PENDENCIAS: &str = include_str!("../../../plugin/skills/pendencias/SKILL.md");
const PENDENCIAS_TEMPLATE: &str = include_str!("../../../plugin/skills/pendencias/template.html");
const METHOD: &str = include_str!("../../../plugin/skills/pinned-method/SKILL.md");
const ARENA: &str = include_str!("../../../plugin/skills/arena/SKILL.md");
const INTERROGATE: &str = include_str!("../../../plugin/skills/interrogate/SKILL.md");
const DESLOP: &str = include_str!("../../../plugin/skills/deslop/SKILL.md");
const UNSLOP: &str = include_str!("../../../plugin/skills/unslop/SKILL.md");

/// Where `install` puts the helper, relative to the plugin directory.
fn helper_path(dir: &Path) -> PathBuf {
    dir.join("skills/tutorial-video/tutorial.mjs")
}

/// Writes the plugin that every session loads with `--plugin-dir`, and returns the helper's path.
pub fn install(dir: &Path) -> std::io::Result<PathBuf> {
    for (name, text) in [
        (".claude-plugin/plugin.json", MANIFEST),
        ("skills/tutorial-video/SKILL.md", SKILL),
        ("skills/tutorial-video/tutorial.mjs", HELPER),
        ("skills/bro/SKILL.md", BRO),
        ("skills/upstash-box/SKILL.md", UPSTASH_BOX),
        ("skills/proposta-blueprint/SKILL.md", PROPOSTA),
        ("skills/proposta-blueprint/template.html", PROPOSTA_TEMPLATE),
        ("skills/pendencias/SKILL.md", PENDENCIAS),
        ("skills/pendencias/template.html", PENDENCIAS_TEMPLATE),
        ("skills/pinned-method/SKILL.md", METHOD),
        ("skills/arena/SKILL.md", ARENA),
        ("skills/interrogate/SKILL.md", INTERROGATE),
        ("skills/deslop/SKILL.md", DESLOP),
        ("skills/unslop/SKILL.md", UNSLOP),
    ] {
        let file = dir.join(name);
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(file, text)?;
    }
    Ok(helper_path(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plugin_lands_on_disk_with_a_helper_the_skill_points_at() {
        let dir = std::env::temp_dir().join(format!("pinned-plugin-test-{}", std::process::id()));
        let helper = install(&dir).unwrap();
        assert_eq!(helper, dir.join("skills/tutorial-video/tutorial.mjs"));
        assert!(std::fs::read_to_string(&helper).unwrap().contains("export async function startTutorial"));
        let skill = std::fs::read_to_string(dir.join("skills/tutorial-video/SKILL.md")).unwrap();
        assert!(skill.starts_with("---\nname: tutorial-video\n"));
        assert!(skill.contains(HELPER_ENV));
        assert!(std::fs::read_to_string(dir.join("skills/bro/SKILL.md")).unwrap().starts_with("---\nname: bro\n"));
        let upstash = std::fs::read_to_string(dir.join("skills/upstash-box/SKILL.md")).unwrap();
        assert!(upstash.starts_with("---\nname: upstash-box\n"));
        assert!(upstash.contains("CLAUDE_CODE_OAUTH_TOKEN"));
        let proposta = std::fs::read_to_string(dir.join("skills/proposta-blueprint/SKILL.md")).unwrap();
        assert!(proposta.starts_with("---\nname: proposta-blueprint\n"));
        assert!(proposta.contains("template.html"));
        let template = std::fs::read_to_string(dir.join("skills/proposta-blueprint/template.html")).unwrap();
        assert!(template.contains("class=\"sheet\""));
        let pendencias = std::fs::read_to_string(dir.join("skills/pendencias/SKILL.md")).unwrap();
        assert!(pendencias.starts_with("---\nname: pendencias\n"));
        assert!(pendencias.contains("template.html"));
        let pendencias_template = std::fs::read_to_string(dir.join("skills/pendencias/template.html")).unwrap();
        assert!(pendencias_template.contains("const ITEMS"));
        assert!(pendencias_template.contains("answers/"));
        assert!(std::fs::read_to_string(dir.join(".claude-plugin/plugin.json")).unwrap().contains("\"name\": \"pinned\""));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_working_method_skills_install_and_name_pinneds_own_tools() {
        let dir = std::env::temp_dir().join(format!("pinned-method-skills-{}", std::process::id()));
        install(&dir).unwrap();
        for (name, text) in [("pinned-method", METHOD), ("arena", ARENA), ("interrogate", INTERROGATE), ("deslop", DESLOP), ("unslop", UNSLOP)] {
            assert!(!text.contains('\u{2014}') && !text.contains('\u{2013}'), "{name} has a long dash");
            let on_disk = std::fs::read_to_string(dir.join("skills").join(name).join("SKILL.md")).unwrap();
            assert!(on_disk.starts_with(&format!("---\nname: {name}\n")), "{name}");
        }
        std::fs::remove_dir_all(dir).unwrap();
        for tool in ["Explorer", "Architect", "Verifier", "delegate_task", "room_open", "plan_set", "plan_close", "memory_search", "task_status", "`architect`", "`arena`", "`interrogate`"] {
            assert!(METHOD.contains(tool), "pinned-method lacks {tool}");
        }
        assert!(ARENA.contains("preset `arena`") && ARENA.contains("orchestrator_capabilities") && ARENA.contains("`Verifier`"));
        assert!(INTERROGATE.contains("preset `interrogate`") && INTERROGATE.contains("Act on") && INTERROGATE.contains("Dismissed"));
    }

    #[test]
    fn the_bundled_pendencias_skill_names_no_person() {
        for (file, text) in [("plugin/skills/pendencias/SKILL.md", PENDENCIAS), ("plugin/skills/pendencias/template.html", PENDENCIAS_TEMPLATE)] {
            assert!(!text.contains("Felipe"), "{file} names a person; it must say \"o usuário\"");
        }
        assert!(PENDENCIAS.contains("description: Como o usuário quer receber perguntas."));
        assert!(PENDENCIAS_TEMPLATE.contains("<title>Pendências</title>"));
    }
}
