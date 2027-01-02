//! Tells plain English without asking anyone, so a translated channel sends out only
//! what isn't. In doubt it says no, and the message is translated.
use std::collections::HashSet;
use std::sync::OnceLock;

/// Words most English sentences are made of.
const WORDS: &str = "\
    a able about above absolute absolutely abuse accept access account achieve achievement across act action \
    active actually add addicted admin adult advice afraid after afternoon again age ago agree aim air alive all \
    allow almost alone along already alright also although always am amazing amd among amount an and angry animal \
    announce announcement annoyed annoying another answer any anymore anyone anything anytime anyways apologize \
    app apparently appeal appear apply appreciate appreciated april are area arent argue arm army around arrive \
    art article as aside ask asleep ass asshole assume at attach attack attempt attention attitude audio august \
    aunt author automatic automatically available average avoid awake award aware away awesome awful baby back bad \
    badly bag bait balance ball ban bank banned bar base basic basically bath battery battle be beat beautiful \
    became because become bed bedroom been beer before beg began begin beginner behavior behaviour behind being \
    believe below benefit beside besides best bet better beyond big bike bill bio bird birth birthday bit bitch \
    black blame blind block blocked blood blow blue board boat body book boost boot bored boring born borrow boss \
    both bother bots bottle bottom bought box boy brain brand bread break breakfast breath breathe bright bring \
    bro broke broken brother brought brown buff bug bugged build building bullshit bunch burn bus business busy \
    but button buy by bypass cable cake call came camera camp can cannot cant car card care careful carry case \
    cash cat catch caught cause center certain chair chance change channel character charge chat cheap cheat \
    cheater cheating check cheers cheese chicken child children chill choice choose city claim class clean clear \
    clearly click climb clip clock close closed clothes cloud clown club clue code coffee cold collect college \
    color colour combat come comeback comfortable comment common community comp company compare compete \
    competitive complain complete completely compress computer concern condition config confirm confuse confused \
    congrats congratulations connect connection consider consistent console contact content context continue \
    control conversation convince cook cookie cooldown cope copy corner correct corrupt cost could couldnt count \
    country couple course cover cow cpu craft crap crash crashed crashes crazy create credit creep crew cringe cry \
    cup curious current currently cursed custom cut cute dad daily dammit damn dance danger dangerous dark data \
    date daughter day dead deaf deal dear death december decide deep default defend defense definitely delay \
    delete deleted demon deny depend describe deserve desk desktop despite detail developer device devs dick did \
    didnt die died difference different difficult dinner dirty disable discord discuss dislike display distance \
    dlss dm dms do does doesnt dog doing dollar done dont door double doubt down download downtime draw drawer \
    dream dress drink drive driver drivers drop dry dude due dumb dungeon dupe during dust each ear early earn \
    earth easier easily east easy eat edge edit edition editor education effect effort egg eight either elite else \
    elsewhere email embed emoji empty enable encounter end enemy energy engine english enjoy enough enter entire \
    entirely episode equal error escape especially even evening event eventually ever every everyone everything \
    evidence evil exact exactly example excellent except excited excuse exist exit expect expensive experience \
    explain explode exploit extension extra extremely eye face fact fail fair fake fall family famous fan fanbase \
    far farm farming fast fat father fault favorite favourite fear feature february feed feel feeling feet fell \
    felt few field fight figure file fill film filter final finally find fine finish finished fire first fish fit \
    five fix fixed flag flash flat flex flick floor flower fly fold follow food foot for force forest forever \
    forget forgot form forum forward found four fox fps frame frames freak free freeze fresh friday friend from \
    front fruit frustrating fsr fuck fucking full fullscreen fully fun functional funny furniture further fuse \
    future game gameplay gamers games gaming garbage garden gas gave general generation genre genuinely get gets \
    getting gift gimme girl give giveaway glad glass glitch global go goal goals goat god goddamn goes going gold \
    gone gonna good got gotta gpu grab graphics grass great green grew grind grinding ground group grow guard \
    guess guide guild gun guns guy guys hack hacked hacker had hair half hall hand handle handy hang happen \
    happened happy harass harassment hard harder hardly hardware has hate hated hates have havent having he head \
    headset heal healer health hear heard heart heat heaven heavy heck held hell hello help her here hes hey hi \
    hidden hide high hilarious hill him hint hire his history hit hitbox hold hole holiday holy home honest \
    honestly honor hope hopefully hoping horrible horror horse hospital host hot hotel hour house how however huge \
    human hundred hungry hunt hurry hurt husband hype i ice id idea idiot if ignore ignored ill illegal im image \
    imagine immediately immune important impossible impressed impressive improve in inappropriate inbox include \
    including increase indeed individual infinite info information input insane insert inside install installed \
    instant instantly instead insult integrate intel intended interested interesting interface internet into \
    invalid invented inventory invis invite involve iron is island isnt issue it item its itself ive jail january \
    jealous jesus job join joke jokes judge july jump june just keep key keyboard kick kicked kid kidding kill \
    killed killing kills kind kinda king kitchen knee knew knife knock know known lady lag laggy laid lake lame \
    land landed lane language laptop large last late lately later latest laugh launch launcher law lazy lead \
    leader leak learn least leave left leg lemme less lesson let lets letter level library lie life light like \
    likely limit limited line link linked list listen literally little live load loading lobby local lock log \
    login logs lonely long look looking looks loot lore lose loser loss lost lot loud love low luck luckily lucky \
    lunch machine mad made magic mail main major make makes man manage many map march mark market marry massive \
    mast match matches matter max maybe me meal mean meant meanwhile measure meat meet meeting member meme memes \
    memory mention mentioned menu message method mid middle midnight might mile milk million min mind mine minimum \
    minor minute mirror miss missed missing mistake mod moderate moderation moderator mods moment monday money \
    monitor month mood moon more morning most mostly mother mountain mouse mouth move movie moving much \
    multiplayer music must mute muted my myself name nasty nearly necessary neck need neighbor neither nerf \
    nervous neutral never new news next nice nickname night nine no nobody noise none noob noobs noon nope normal \
    normally north nose not note nothing notice notification november now npc nsfw number nvidia obvious obviously \
    october odd of off offer office offline often oh oil ok okay old on once one ones online only onto ooh open \
    operator opinion opponent option or orange order ordinary original other otherwise our ourselves out output \
    outside oven over overall overlay overpowered own owned owner page paid pain paint pair paper parent parents \
    park part particular party pass password past patch patches path pathetic patience pause pay pc peace peak pen \
    penalty people perfect perform performance perhaps permanent permission permissions person personal personally \
    pfp phone photo pick picture piece ping pink piss pissed pixel pizza place plan plane plant plate play player \
    playing please plenty plot plus pocket point pointless police polite poll poor popular port position possible \
    post potato pound pov power powerful practice predict prefer prepare present press pretty preview previous \
    price print prior private prize pro probably problem process product profile program project promise proof \
    proper protect proud prove proven public pull punch purple purpose push put quality queen quest question quick \
    quickly quiet quit quite quote race racism racist radio rage raid rain raise ram ran random randomly rank \
    ranked ranking rant rare rate rather rating reach react reaction read ready real realistic realize really \
    reason receive recent recently recommend record red reference refresh refund refuse region regular reinstall \
    related relax relay release remake remember remind remove repair repeat reply report request requirement reset \
    resolution resource respawn respect respond rest restart result retry return reveal revenge review reward rich \
    ride ridiculous rig right ring river road rock role roles roll rolled room rough round routine row rude ruin \
    ruined rule rules run rush sad safe safety said sale salt salty same sand sat saturday save saw say saying \
    scam scammer scammers scared scary school science score screen screenshot script scroll sea search season seat \
    second secret secure see seem seen selfish sell send sense sent sentence separate september serious seriously \
    serve server service session set setting settle setup seven several severe shader shame shape share sharp she \
    ship shirt shit shitty shoe shoot shooter shop short shot should shoulder shouldnt shout show shower shut shy \
    sick side sign signal silent silly silver similar simple simply since sing single sink sir sister sit site \
    situation six size skill skills skin skip sky slap sleep sleepy slept slow slowly slur slurs small smart smell \
    smile smoke smooth smurf snack snake snow so soft software sold solid solo solution solve some somebody \
    someday somehow someone something sometimes somewhat somewhere song soon sorry sort sorta sound soup source \
    south space spam spamming spawn speak special specific specs spectate speed spell spend spent spin spoke sport \
    spot spread spring squad square stable stack staff stage stair stand standard star start stat state station \
    stats stay steal stealth step stick sticker still stole stomach stone stood stop storage store storm story \
    straight strange strat strategy streamer streaming street stress stretch strong stuck student study stuff \
    stupid stupidly stutter stuttering style subject subscribe such suck sucks sudden suddenly sugar suggest \
    summer sun sunday super supper support suppose supposed sure surprise sus suspicious swear sweat sweaty sweet \
    swim switch sync system table tail take talk talking tank target taste taught tax tea teach team teammate \
    teammates tech technically tell temp temporary ten terrible test text than thank thanks that thats the theater \
    their them themselves then there therefore theres these they theyre thick thin thing things think third thirty \
    this tho those though thought thousand thread threat three threw through throw throwing thursday thus ticket \
    tie tier till time timed timeout tiny tip tire tired title to today together toggle told tomorrow ton tone \
    tongue tonight tons too took tool tooth top topic total touch toward town toxic toy track trade traffic \
    trailer train translate translation trash travel tree tricky tried trip triple troll trolling trouble truck \
    trust truth try trying tryna tuesday tune turn tutorial twelve twenty twice two type typical typing typo u \
    ugly ultra unban unbanned uncle under underrated understand understood unfortunately uninstall unique unless \
    unlike unlock unlucky unmute unmuted unreal until up upcoming update upgrade upload upset ur us use used \
    useful useless user username usual usually valid value verified verify version very vibe vibes victim victory \
    video view village violate violation virus visible visit visual voice volume vote vs wagon wait waiting walk \
    wall walls wanna want wants warm warn warned warning was wash wasnt waste wasted watch water wave way we weak \
    weapon wear weather website wednesday week weekend weight weird welcome well welp went were west wet what \
    whatever whats wheel when whenever where wherever whether which while white who whoa whoever whole wholesome \
    whose why wide wider widow wife wild will willing win wind window winner winning winter wipe wire wireless \
    wiring wise wish with without woke woman women won wonder wonderful wondering wont wood word work worked works \
    world worry worse worst worth would wouldnt wow wrap wrist write written wrong wrote yall yard yeah year years \
    yeet yellow yes yesterday yet yikes you young your youre yourself yup zero zone zoom \
";

/// What a short answer in a chat often is, in any language.
const CHAT: &str = "\
    afaik afk ah ahh aight asap aww ayo based bc bet brb bruh btw bye cool cus cuz damn dw ew ez fam ffs fr fyi gg \
    ggs gj gl gtfo haha hahaha hbu hf highkey hmm hmmm homie huh idc idk ight iirc ikr imo irl jk k kekw kk l \
    lemme lmao lmaooo lmfao lmk lol lowkey nah ngl noo nooo nope np nvm omfg omg ong oof pls plz pog poggers ppl \
    rip rlly rn same sheesh smh sry stfu sup tbh thx til tldr tmr tmrw true ty tysm ugh w wassup wbu wdym wow wsg \
    wtf wth wyd xd ya yea yep yoo yooo \
";

/// Words other languages can't do without and English doesn't have.
const OTHER: &str = "\
    aber acha ada ahoj ahora ai ako aku al ale ama amigo anche ang ano apa aqui ar att auch auf aur avec az ba \
    bardzo bem ben bhai bien bir bisa bonjour bu buena bueno ce cette che chto ciao co cok com comme como con cosa \
    cu cua cuando czesc czy da dan danke dans das dat de degil dekuji del dela della dem dengan der des det deze \
    di dit dla donde dove du duoc dzieki e een egy ei ein eine einen el ela ele ella elle er eres es eso est esta \
    estas este esto estoy et eu evet foi gak geen gli goed gracias grazie haan haben hacer hai hallo har hast hay \
    hayir heb heeft hej het hij hindi ho hoe hogy hola hur hva hvordan ich icin igen ihr ik ikaw ikke il ils ini \
    inte io isso ist ito itu iya ja jag jak je jeg jest jij joo jsem jsi juga ka kaise kak kalau kamu kamusta kann \
    khong kiitos ko kya kyu la lagi lang las le lei les lo los lui ma maar mais mal mam mas mau med mera merci \
    merhaba met meu mga mig minha mit mita mnie moi molto muito multumesc mutta muy na naar nada nahi naman nao \
    nasil ne nein nej nel nem neni ng nggak nhung nicht nie niet noch nog non nos nous nu nur nyet obrigada \
    obrigado och oder og olen onde oo ook ou oui para pas pentru perche pero po por porque privet proc puede que \
    questa questo qui quien quiero quoi sa salut sau saya schon se sei sen ser si sie sind siya som sono soy \
    spasibo stasera su sudah suis sunt sur szia tack tak takk tamam tambem tengo tera tidak todo toi tres tu tudo \
    tylko uber um uma un una und uno untuk vad vagy van var ve voce voces von voor vou vous waar wat wel wenn wer \
    wie wiem wij wir wo yang yo yok ze zijn zu \
";

/// Words other languages write the same way, which prove nothing.
const SHARED: &str = "a am an as at do go he i in is it me no on or so us we will was man war hat also her has pro per fan dog \
    hand arm land wind winter sand warm gold ring tag bad rest normal animal total final real idea hotel hospital taxi video \
    radio internet online server chat game gamer bro ok okay test team computer admin mod ban discord stream lag ping fat kind \
    bald rate not art gift rat rot most mama papa baby color popular central local material original";

fn set(s: &'static str) -> HashSet<&'static str> {
    s.split_whitespace().collect()
}

/// Whether a word is known as it is, or without its ending.
fn known(w: &str, words: &HashSet<&str>) -> bool {
    if words.contains(w) {
        return true;
    }
    // Drawn out, as in "soo" or "noo".
    if w.len() > 2 && w.as_bytes()[w.len() - 1] == w.as_bytes()[w.len() - 2] && words.contains(&w[..w.len() - 1]) {
        return true;
    }
    ["s", "es", "d", "ed", "ing", "er", "r", "est", "ly", "y", "ies", "ied"].iter().any(|end| {
        let Some(stem) = w.strip_suffix(end).filter(|s| s.len() > 2) else { return false };
        let b = stem.as_bytes();
        // stop, stopped; make, making; try, tried
        let twice = b[b.len() - 1] == b[b.len() - 2] && words.contains(&stem[..stem.len() - 1]);
        words.contains(stem)
            || twice
            || words.contains(format!("{stem}e").as_str())
            || words.contains(format!("{stem}y").as_str())
    })
}

pub fn english(text: &str) -> bool {
    static LISTS: OnceLock<[HashSet<&str>; 4]> = OnceLock::new();
    let [words, chat, other, shared] = LISTS.get_or_init(|| [set(WORDS), set(CHAT), set(OTHER), set(SHARED)]);
    // A letter English doesn't have.
    if text.chars().any(|c| c.is_alphabetic() && !c.is_ascii()) {
        return false;
    }
    let said: Vec<String> = text
        .split_whitespace()
        .filter(|w| !w.contains("://") && !w.starts_with(['@', '#', ':']))
        .flat_map(|w| w.split(|c: char| !c.is_ascii_alphanumeric() && !"'\u{2019}".contains(c)))
        .map(|w| w.replace(['\'', '\u{2019}'], "").to_ascii_lowercase())
        // Numbers and names of things, such as 9800X3D, say nothing.
        .filter(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphabetic()))
        // "yooooo" is "yoo"
        .map(|w| {
            let b = w.as_bytes();
            let keep = |i: usize| i < 2 || b[i] != b[i - 1] || b[i] != b[i - 2];
            w.chars().enumerate().filter(|(i, _)| keep(*i)).map(|(_, c)| c).collect::<String>()
        })
        .collect();
    // Words that prove nothing don't count, unless there's nothing else.
    let telling: Vec<&String> = said.iter().filter(|w| !shared.contains(w.as_str())).collect();
    let foreign = said.iter().filter(|w| other.contains(w.as_str())).count();
    let sure = telling.iter().filter(|w| known(w, words)).count();
    let chat = telling.iter().filter(|w| chat.contains(w.as_str()) && !known(w, words)).count();
    match foreign {
        0 => (sure + chat) * 5 >= telling.len() * 3,
        // A name or a quoted word in a long enough sentence.
        n => sure >= 5 * n && sure * 4 >= telling.len() * 3,
    }
}

#[cfg(test)]
mod tests {
    use super::english;

    #[test]
    fn plain_english_stays_here() {
        let wrong: Vec<&str> = [
            "lol",
            "what",
            "I don't think that's right",
            "yeah bro you can't do that here",
            "The new battery got through the whole night with 41% left, so we can probably drop the second one",
            "who muted him?",
            "@Mira thanks!",
            "gg",
            "Coffee first.",
            "Nice!",
            "I'll write it up tomorrow.",
            "Found it, it was in the drawer with the fuses.",
            "Wind is picking up, so I tied the mast down twice.",
            "Can someone check the east antenna when they\u{2019}re up there?",
            "Does anyone still have the old wiring diagram?",
            "u got banned for spamming",
            "stopped working after the update",
            "He lives in Los Angeles now and he really likes it there",
        ]
        .into_iter()
        .filter(|s| !english(s))
        .collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    #[test]
    fn anything_else_is_translated() {
        let wrong: Vec<&str> = [
            "我反正不开帧生成能玩",
            "hola amigo como estas",
            "no me gusta",
            "das ist man so",
            "ich will das nicht",
            "je ne sais pas",
            "não sei o que fazer",
            "как дела",
            "mas o menos bro",
            "was machst du da",
            "kamusta ka na",
            "ok 我知道了",
            "quiero jugar the game",
            "ik ga naar huis",
            "hola",
            "gracias",
            "bonjour",
            "danke bro",
            "buenos dias",
            "che ore sono",
            "tamam",
            "mau main game",
            "hat er was",
            "guten morgen",
            "jaki masz problem",
            "terima kasih",
            "bom dia",
            "a la noche juego",
            "on joue ce soir",
            "vamos jugar",
            "obrigado mano",
            "nie wiem co to jest",
            "cosa fai in the game stasera amico mio",
        ]
        .into_iter()
        .filter(|s| english(s))
        .collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    #[test]
    fn a_chat_is_told_apart() {
        let stays = [
            "bro why did he get muted lol",
            "i swear this game is so laggy today",
            "anyone wanna play valorant",
            "The server went down again, can an admin look at it?",
            "my gpu died yesterday and now I'm stuck on integrated graphics",
            "whats the best settings for 1440p",
            "I'd rather wait for the next patch tbh",
            "mods please ban this guy he keeps posting scams",
            "thats crazy",
            "good morning chat",
            "when does the event start",
            "nvm fixed it",
            "we need more moderators on weekends",
            "how do I change my nickname here",
            "bruh moment",
            "the frame generation is broken on amd cards",
            "that was hilarious",
            "Congratulations!",
            "need help",
            "this update sucks",
            "where can i report someone",
            "I got a 9800X3D and a 5070 Ti",
            "stop pinging everyone",
            "appreciate it man",
            "yooo no way",
            "can somebody explain why I keep getting kicked",
            "ayo who pinged me",
            "I'm gonna uninstall this trash game",
            "It's literally unplayable on my laptop",
            "check your dms",
            "My ticket hasn't been answered for three days",
            "what a goal",
            "do you guys know if the beta is open yet",
            "Try verifying your files and restarting",
            "that boss fight took me four hours",
            "im so tired man",
            "ya same",
            "sounds good, see you there",
            "he was advertising another server in general",
            "Happy new year everyone!!",
            "any recommendations for a cheap monitor",
            "lemme check",
            "soooo true",
            "Is DLSS better than FSR?",
            "my cat just walked over the keyboard",
            "Warned him twice already, next one is a ban",
            "frame gen adds too much input lag for me",
            "I honestly prefer the older version",
            "who else is excited for tonight",
            "where'd you get that wallpaper",
        ];
        let goes = [
            "alguien juega hoy",
            "que tal todos",
            "no entiendo nada",
            "vale pues luego hablamos",
            "ese mod es un pesado",
            "quem quer jogar agora",
            "esse jogo ta muito lagado",
            "salut ca va",
            "c'est trop cher",
            "je suis mort",
            "kann mir jemand helfen",
            "das spiel ist kaputt",
            "wann kommt das update",
            "chi gioca stasera",
            "non funziona niente",
            "wie gaat er mee",
            "server mati lagi",
            "ada yang mau mabar",
            "siapa yang online",
            "kto gra dzisiaj",
            "oyun neden acilmiyor",
            "sunucu coktu",
            "gg bien joue",
            "buenas noches",
            "hvem vil spille",
            "bhai kya kar raha hai",
            "ano ginagawa mo",
            "ti amo",
            "server down ho gaya",
            "privet kak dela",
            "no problem amigo",
            "vamos",
            "perdon",
            "feliz ano nuevo a todos",
            "alguem sabe quando sai o patch",
            "mi pc no aguanta",
            "la partida fue increible",
            "que juego es",
            "porfa ayuda",
            "bonne nuit",
            "on se retrouve demain",
            "frohes neues jahr",
            "server ist wieder online",
            "welches spiel ist gut",
            "ma che problema hai",
            "buonanotte",
            "ik snap er niks van",
            "gelukkig nieuwjaar",
            "selamat malam semua",
            "lagi main apa",
            "gimana cara masuk",
            "oyuna gelen var mi",
            "naber",
            "co tam",
            "ktos chce pograc",
            "maganda umaga",
            "tara laro tayo",
            "main karte hain",
            "hallo leute",
            "super spiel",
            "no bueno",
            "necesito un admin",
            "la base es mia",
            "esta roto el server",
            "vi ses imorgen",
            "ska vi spela",
            "te quiero",
            "hasta luego",
        ];
        let wrong: Vec<&str> =
            (stays.into_iter().filter(|s| !english(s))).chain(goes.into_iter().filter(|s| english(s))).collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
