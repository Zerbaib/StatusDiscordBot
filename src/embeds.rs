//! Discord embeds used by the bot.

use poise::serenity_prelude::{Colour, CreateEmbed};

pub fn shutdown(name: &str) -> CreateEmbed {
    CreateEmbed::new()
        .title("WARNING")
        .description(format!("**The server ``{name}``**\nis **OFFLINE**!"))
        .colour(Colour::RED)
}

pub fn boot(name: &str) -> CreateEmbed {
    CreateEmbed::new()
        .title("END OF WARNING")
        .description(format!("**The server ``{name}``**\nis **ONLINE** again!"))
        .colour(Colour::DARK_GREEN)
}

pub fn maintenance(name: &str, option: &str, enabled: bool) -> CreateEmbed {
    CreateEmbed::new()
        .title("Server config change")
        .description(format!(
            "Server configuration has been updated:\n\n**NAME**: {name}\n**OPTION**: {option}\n**STATUS**: {enabled}"
        ))
        .colour(Colour::ORANGE)
}

pub fn added(name: &str, ip: &str) -> CreateEmbed {
    CreateEmbed::new()
        .title("Server added")
        .description(format!(
            "Server has been added:\n\n**NAME**: {name}\n**IP**: {ip}"
        ))
        .colour(Colour::DARK_GREEN)
}

pub fn removed(name: &str, ip: &str) -> CreateEmbed {
    CreateEmbed::new()
        .title("Server deleted")
        .description(format!(
            "Server has been deleted:\n\n**NAME**: {name}\n**IP**: {ip}"
        ))
        .colour(Colour::DARK_RED)
}
