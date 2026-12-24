// Jen systémový engine s Chromiem (Windows): odkaz na stejném webu, nad kterým se zastaví myš, se
// začne stahovat ještě před kliknutím. Stáhne se jen samotná stránka, skripty na ní se nespustí.
// Vynechané jsou odkazy s parametry a odhlášení – ty mohou na serveru něco udělat.
(() => {
  if (window !== top || !/^https:/.test(location.protocol)) return;
  if (!(HTMLScriptElement.supports && HTMLScriptElement.supports('speculationrules'))) return;
  const add = () => {
    if (document.querySelector('script[type=speculationrules]')) return;   // web má vlastní pravidla
    const s = document.createElement('script');
    s.type = 'speculationrules';
    s.textContent = JSON.stringify({ prefetch: [{
      where: { and: [
        { href_matches: '/*' },
        { not: { href_matches: '/*\\?*' } },
        { not: { href_matches: ['/*logout*', '/*log-out*', '/*signout*', '/*sign-out*', '/*odhlas*', '/*delete*', '/*remove*', '/*smazat*'] } },
        { not: { selector_matches: '[download],[rel~=nofollow],[target=_blank]' } },
      ] },
      eagerness: 'moderate',
    }] });
    (document.head || document.documentElement).append(s);
  };
  if (document.readyState === 'loading') addEventListener('DOMContentLoaded', add, { once: true });
  else add();
})();
