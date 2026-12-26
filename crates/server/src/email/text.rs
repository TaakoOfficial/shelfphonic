//! What the server writes in mail, in each language it can. Every message is one `match` over
//! [`Language`], so a language can't be added, or a message, without all of them.
//! See ADR 0041.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::db::{self, Db};
use crate::error::Result;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    Es,
    Fr,
    De,
}

use Language::{De, En, Es, Fr};

/// A message's subject and text.
pub struct Written {
    pub subject: String,
    pub text: String,
}

fn written(subject: impl Into<String>, text: String) -> Written {
    Written { subject: subject.into(), text }
}

impl Language {
    pub const ALL: [Self; 4] = [En, Es, Fr, De];

    fn code(self) -> &'static str {
        match self {
            En => "en",
            Es => "es",
            Fr => "fr",
            De => "de",
        }
    }

    /// What an account chose; English until it chooses.
    pub async fn of(db: &Db, user_id: &str) -> Result<Self> {
        let code: Option<String> = db::query_scalar("SELECT language FROM email_languages WHERE user_id = ?")
            .bind(user_id)
            .fetch_optional(&db.read)
            .await?;
        Ok(Self::from_code(code.as_deref()))
    }

    pub fn from_code(code: Option<&str>) -> Self {
        Self::ALL.into_iter().find(|language| Some(language.code()) == code).unwrap_or_default()
    }

    pub async fn choose(self, db: &Db, user_id: &str) -> Result<()> {
        db::query(
            "INSERT INTO email_languages (user_id, language) VALUES (?1, ?2)
             ON CONFLICT (user_id) DO UPDATE SET language = ?2",
        )
        .bind(user_id)
        .bind(self.code())
        .execute(&db.write)
        .await?;
        Ok(())
    }

    pub fn confirm_address(self, username: &str, code: &str) -> Written {
        match self {
            En => written(
                "Confirm your email address",
                format!(
                    "Someone signed in to Shelfphonic as {username} gave this address.\n\nIf that was \
                     you, type this code on the email settings page within an hour:\n\n    {code}\n\nIf it \
                     wasn't, ignore this message.\n"
                ),
            ),
            Es => written(
                "Confirma tu dirección de correo",
                format!(
                    "Alguien que inició sesión en Shelfphonic como {username} indicó esta dirección.\n\n\
                     Si fuiste tú, escribe este código en la página de ajustes de correo antes de una \
                     hora:\n\n    {code}\n\nSi no fuiste tú, ignora este mensaje.\n"
                ),
            ),
            Fr => written(
                "Confirmez votre adresse e-mail",
                format!(
                    "Une personne connectée à Shelfphonic sous le nom {username} a indiqué cette \
                     adresse.\n\nSi c’était vous, saisissez ce code sur la page des réglages d’e-mail \
                     dans l’heure :\n\n    {code}\n\nSinon, ignorez ce message.\n"
                ),
            ),
            De => written(
                "Bestätigen Sie Ihre E-Mail-Adresse",
                format!(
                    "Jemand, der als {username} bei Shelfphonic angemeldet ist, hat diese Adresse \
                     angegeben.\n\nWaren Sie das, geben Sie diesen Code innerhalb einer Stunde auf der \
                     Seite mit den E-Mail-Einstellungen ein:\n\n    {code}\n\nWenn nicht, ignorieren Sie \
                     diese Nachricht.\n"
                ),
            ),
        }
    }

    pub fn address_changed(self, username: &str) -> Written {
        match self {
            En => written(
                "Your Shelfphonic email address was changed",
                format!(
                    "The email address of the Shelfphonic account {username} was changed, and mail about \
                     it no longer comes here.\n\nIf you didn't do this, ask an administrator for help.\n"
                ),
            ),
            Es => written(
                "Se ha cambiado tu dirección de correo en Shelfphonic",
                format!(
                    "Se ha cambiado la dirección de correo de la cuenta de Shelfphonic {username}, y los \
                     avisos sobre ella ya no llegan aquí.\n\nSi no lo hiciste tú, pide ayuda a un \
                     administrador.\n"
                ),
            ),
            Fr => written(
                "Votre adresse e-mail Shelfphonic a été modifiée",
                format!(
                    "L’adresse e-mail du compte Shelfphonic {username} a été modifiée, et les messages \
                     le concernant n’arrivent plus ici.\n\nSi ce n’est pas vous, demandez de l’aide à un \
                     administrateur.\n"
                ),
            ),
            De => written(
                "Ihre E-Mail-Adresse bei Shelfphonic wurde geändert",
                format!(
                    "Die E-Mail-Adresse des Shelfphonic-Kontos {username} wurde geändert. Nachrichten \
                     dazu kommen nicht mehr hierher.\n\nWenn Sie das nicht waren, bitten Sie einen \
                     Administrator um Hilfe.\n"
                ),
            ),
        }
    }

    pub fn reset_password(self, username: &str, minutes: i64, link: &str) -> Written {
        match self {
            En => written(
                "Choose a new Shelfphonic password",
                format!(
                    "A new password was asked for the Shelfphonic account {username}.\n\nTo choose one, \
                     open this link within {minutes} minutes. It works once.\n\n{link}\n\nIf you didn't \
                     ask, ignore this message. Your password has not changed.\n"
                ),
            ),
            Es => written(
                "Elige una contraseña nueva de Shelfphonic",
                format!(
                    "Se ha pedido una contraseña nueva para la cuenta de Shelfphonic {username}.\n\nPara \
                     elegirla, abre este enlace antes de {minutes} minutos. Funciona una sola vez.\n\n\
                     {link}\n\nSi no la pediste, ignora este mensaje. Tu contraseña no ha cambiado.\n"
                ),
            ),
            Fr => written(
                "Choisissez un nouveau mot de passe Shelfphonic",
                format!(
                    "Un nouveau mot de passe a été demandé pour le compte Shelfphonic {username}.\n\n\
                     Pour le choisir, ouvrez ce lien dans les {minutes} minutes. Il ne sert qu’une \
                     fois.\n\n{link}\n\nSi vous n’avez rien demandé, ignorez ce message. Votre mot de \
                     passe n’a pas changé.\n"
                ),
            ),
            De => written(
                "Neues Passwort für Shelfphonic wählen",
                format!(
                    "Für das Shelfphonic-Konto {username} wurde ein neues Passwort angefordert.\n\nUm es \
                     zu wählen, öffnen Sie diesen Link innerhalb von {minutes} Minuten. Er \
                     funktioniert nur einmal.\n\n{link}\n\nWenn Sie nichts angefordert haben, \
                     ignorieren Sie diese Nachricht. Ihr Passwort wurde nicht geändert.\n"
                ),
            ),
        }
    }

    pub fn password_changed(self, username: &str) -> Written {
        match self {
            En => written(
                "Your Shelfphonic password was changed",
                format!(
                    "The password of the Shelfphonic account {username} was changed through a link sent \
                     to this address. It is signed out everywhere.\n\nIf you didn't do this, ask an \
                     administrator for help at once.\n"
                ),
            ),
            Es => written(
                "Se ha cambiado tu contraseña de Shelfphonic",
                format!(
                    "La contraseña de la cuenta de Shelfphonic {username} se ha cambiado con un enlace \
                     enviado a esta dirección. Se ha cerrado la sesión en todas partes.\n\nSi no lo \
                     hiciste tú, pide ayuda a un administrador enseguida.\n"
                ),
            ),
            Fr => written(
                "Votre mot de passe Shelfphonic a été modifié",
                format!(
                    "Le mot de passe du compte Shelfphonic {username} a été modifié au moyen d’un lien \
                     envoyé à cette adresse. Le compte est déconnecté partout.\n\nSi ce n’est pas vous, \
                     demandez immédiatement de l’aide à un administrateur.\n"
                ),
            ),
            De => written(
                "Ihr Shelfphonic-Passwort wurde geändert",
                format!(
                    "Das Passwort des Shelfphonic-Kontos {username} wurde über einen Link geändert, der \
                     an diese Adresse geschickt wurde. Das Konto ist überall abgemeldet.\n\nWenn Sie \
                     das nicht waren, bitten Sie sofort einen Administrator um Hilfe.\n"
                ),
            ),
        }
    }

    fn request_subject(self, title: &str) -> String {
        match self {
            En => format!("Your request for {title}"),
            Es => format!("Tu petición de {title}"),
            Fr => format!("Votre demande pour {title}"),
            De => format!("Ihre Anfrage zu {title}"),
        }
    }

    pub fn request_fulfilled(self, title: &str) -> Written {
        let text = match self {
            En => format!("Your request for \"{title}\" was fulfilled.\n"),
            Es => format!("Tu petición de «{title}» se ha atendido.\n"),
            Fr => format!("Votre demande pour « {title} » a été satisfaite.\n"),
            De => format!("Ihre Anfrage zu „{title}“ wurde erfüllt.\n"),
        };
        written(self.request_subject(title), text)
    }

    /// The reason is in the words of whoever declined it.
    pub fn request_declined(self, title: &str, reason: &str) -> Written {
        let text = match self {
            En => format!("Your request for \"{title}\" was declined.\n\nThe reason given:\n{reason}\n"),
            Es => format!("Tu petición de «{title}» se ha rechazado.\n\nEl motivo indicado:\n{reason}\n"),
            Fr => format!("Votre demande pour « {title} » a été refusée.\n\nLe motif indiqué :\n{reason}\n"),
            De => format!("Ihre Anfrage zu „{title}“ wurde abgelehnt.\n\nDie Begründung:\n{reason}\n"),
        };
        written(self.request_subject(title), text)
    }

    /// `more` counts the episodes beyond those named.
    pub fn new_episodes(self, podcast: &str, titles: &[String], more: usize, link: Option<&str>) -> Written {
        let (subject, heading, rest) = match self {
            En => (
                format!("New episodes of {podcast}"),
                format!("New in {podcast}:"),
                format!("and {more} more"),
            ),
            Es => (
                format!("Episodios nuevos de {podcast}"),
                format!("Novedades en {podcast}:"),
                format!("y {more} más"),
            ),
            Fr => (
                format!("Nouveaux épisodes de {podcast}"),
                format!("Nouveautés dans {podcast} :"),
                format!("et {more} de plus"),
            ),
            De => (
                format!("Neue Folgen von {podcast}"),
                format!("Neu in {podcast}:"),
                format!("und {more} weitere"),
            ),
        };
        let mut text = format!("{heading}\n\n");
        for title in titles {
            text.push_str(&format!("- {title}\n"));
        }
        if more > 0 {
            text.push_str(&format!("- {rest}\n"));
        }
        if let Some(link) = link {
            text.push_str(&format!("\n{link}\n"));
        }
        written(subject, text)
    }

    /// What ends every notification. `link` leads to the settings that turn them off.
    pub fn footer(self, link: Option<&str>) -> String {
        let at = |word: &str| link.map(|link| format!(" {word} {link}")).unwrap_or_default();
        match self {
            En => format!(
                "\nYou asked to be told about this. To stop, change your email settings{}.\n",
                at("at")
            ),
            Es => format!(
                "\nPediste recibir este aviso. Para dejar de recibirlo, cambia tus ajustes de correo{}.\n",
                at("en")
            ),
            Fr => format!(
                "\nVous avez demandé à en être informé. Pour ne plus l’être, modifiez vos réglages \
                 d’e-mail{}.\n",
                at("sur")
            ),
            De => format!(
                "\nSie wollten darüber benachrichtigt werden. Zum Abbestellen ändern Sie Ihre \
                 E-Mail-Einstellungen{}.\n",
                at("unter")
            ),
        }
    }

    /// The text beside a book sent to an e-reader. Its subject is the book's title.
    pub fn book(self) -> &'static str {
        match self {
            En => "Sent to your reading device by Shelfphonic.\n",
            Es => "Enviado a tu dispositivo de lectura por Shelfphonic.\n",
            Fr => "Envoyé à votre liseuse par Shelfphonic.\n",
            De => "Von Shelfphonic an Ihr Lesegerät gesendet.\n",
        }
    }

    pub fn test(self) -> Written {
        match self {
            En => written(
                "Shelfphonic test message",
                "This is a test from your Shelfphonic server. Outgoing mail works.\n".to_owned(),
            ),
            Es => written(
                "Mensaje de prueba de Shelfphonic",
                "Esto es una prueba de tu servidor Shelfphonic. El correo saliente funciona.\n".to_owned(),
            ),
            Fr => written(
                "Message d’essai de Shelfphonic",
                "Ceci est un essai de votre serveur Shelfphonic. L’envoi d’e-mails fonctionne.\n".to_owned(),
            ),
            De => written(
                "Testnachricht von Shelfphonic",
                "Dies ist ein Test Ihres Shelfphonic-Servers. Der E-Mail-Versand funktioniert.\n".to_owned(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every message, filled with words that must all come out again.
    fn all(language: Language) -> Vec<(Written, Vec<&'static str>)> {
        let titles = ["Episode one".to_owned()];
        let plain = |text: String| written("x", text);
        vec![
            (language.confirm_address("ada", "123456"), vec!["ada", "123456"]),
            (language.address_changed("ada"), vec!["ada"]),
            (language.reset_password("ada", 30, "https://x/reset#t"), vec!["ada", "30", "https://x/reset#t"]),
            (language.password_changed("ada"), vec!["ada"]),
            (language.request_fulfilled("Emma"), vec!["Emma"]),
            (language.request_declined("Emma", "No copy"), vec!["Emma", "No copy"]),
            (
                language.new_episodes("Show", &titles, 7, Some("https://x/p")),
                vec!["Show", "Episode one", "7", "https://x/p"],
            ),
            (plain(language.footer(Some("https://x/s"))), vec!["https://x/s"]),
            (plain(language.book().to_owned()), vec!["Shelfphonic"]),
            (language.test(), vec!["Shelfphonic"]),
        ]
    }

    #[test]
    fn every_language_has_every_message() {
        for language in Language::ALL {
            assert_eq!(Language::from_code(Some(language.code())), language);
            for (index, ((message, wanted), (english, _))) in
                all(language).into_iter().zip(all(En)).enumerate()
            {
                assert!(
                    !message.subject.is_empty() && !message.text.trim().is_empty(),
                    "{language:?} {index}"
                );
                for word in wanted {
                    let whole = format!("{}\n{}", message.subject, message.text);
                    assert!(whole.contains(word), "{language:?} {index}: {word} is missing from {whole}");
                }
                if language != En {
                    assert_ne!(message.text, english.text, "{language:?} {index} is not translated");
                }
                assert!(!message.subject.contains('\n'), "{language:?} {index}");
            }
        }
        assert_eq!(Language::from_code(Some("xx")), En);
        assert_eq!(Language::from_code(None), En);
    }

    #[test]
    fn without_a_public_address_nothing_points_anywhere() {
        for language in Language::ALL {
            assert!(language.footer(None).trim_end().ends_with('.'));
            assert!(!language.new_episodes("Show", &[], 0, None).text.contains("- "));
        }
    }
}
