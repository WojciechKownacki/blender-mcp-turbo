<div align="center">

# Blender MCP Turbo

**Powiedz, co chcesz. Blender to zbuduje.**<br>
Jedna wtyczka, dzięki której **Claude Code** i **Codex** modelują, oświetlają, animują i renderują w Blenderze otwartym na Twoim ekranie.

<img src="docs/images/hero.webp" width="100%" alt="Wpisane zdanie zamienia się w latającą wyspę z domkiem, wodospadem i latarniami, zbudowaną krok po kroku w Blenderze">

<sub>Prawdziwa scena zbudowana przez tę wtyczkę: <a href="docs/examples/island.json">31 wywołań i 346 kroków</a>, 0,74 s pracy w Blenderze.<br>Plan przygotował wcześniej model AI w wielu próbach; czasu jego myślenia tu nie liczymy. Film wyrenderowano potem.</sub>

[**Instalacja w minutę**](#instalacja-w-minutę) &nbsp;·&nbsp; [O co możesz poprosić](#o-co-możesz-poprosić) &nbsp;·&nbsp; [Szybkość](#szybkość) &nbsp;·&nbsp; [Bezpieczeństwo](#bezpieczeństwo) &nbsp;·&nbsp; [English](README.md)

</div>

## Instalacja w minutę

Potrzebujesz [Blendera 5.3 lub nowszego](https://www.blender.org/download/) i jednego z dwóch asystentów. Bez Pythona, bez Rusta, bez kopiowania kluczy.

**Claude Code**

```
claude plugin marketplace add WojciechKownacki/blender-mcp-turbo
claude plugin install blender@blender-mcp
```

**Codex**

```
codex plugin marketplace add WojciechKownacki/blender-mcp-turbo
codex plugin add blender@blender-mcp
```

Zacznij nową rozmowę i napisz:

> Zainstaluj dodatek do Blendera i otwórz Blendera.

To wszystko. Od teraz prosisz, a rzeczy się pojawiają.

## O co możesz poprosić

<table>
<tr>
<td width="25%"><img src="docs/images/cottage.webp" alt="Obracający się domek na małej wyspie"></td>
<td width="25%"><img src="docs/images/sword.webp" alt="Obracający się miecz"></td>
<td width="25%"><img src="docs/images/chest.webp" alt="Obracająca się skrzynia"></td>
<td width="25%"><img src="docs/images/armchair.webp" alt="Obracający się fotel"></td>
</tr>
<tr align="center">
<td><b>27 ms</b>, jedno polecenie<br><a href="docs/examples/cottage.json">wszystkie kroki</a></td>
<td><b>51 ms</b>, jedno polecenie<br><a href="docs/examples/sword.json">wszystkie kroki</a></td>
<td><b>47 ms</b>, jedno polecenie<br><a href="docs/examples/chest.json">wszystkie kroki</a></td>
<td><b>70 ms</b>, jedno polecenie<br><a href="docs/examples/armchair.json">wszystkie kroki</a></td>
</tr>
</table>

- *„Zrób kuter rybacki w stylu low poly, około czterech metrów, z podniszczonym niebieskim kadłubem.”*
- *„To zdjęcie mojego krzesła. Odtwórz je i porównaj zarys ze zdjęciem.”*
- *„Ta siatka wygląda na uszkodzoną. Znajdź dziury i odwrócone ściany i napraw je.”*
- *„Dodaj robotowi szkielet i krótką animację machania, potem wyrenderuj go z przodu.”*
- *„Wyeksportuj skrzynkę jako glb, z trzema lżejszymi wersjami do gry.”*

Asystent ogląda swoją pracę: dostaje prawdziwe wymiary, kontrolę każdej siatki i obrazy nawet z dziewięciu stron, więc poprawia błąd, zanim go zauważysz.

## Szybkość

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/race-models-dark.svg">
  <img src="docs/images/race-models-light.svg" width="100%" alt="Budowa czterech modeli i obraz każdego z nich: ta wtyczka 287 ms, Blender Lab MCP 6,5 s, mcp-for-blender 594 ms">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/bars-speed-dark.svg">
  <img src="docs/images/bars-speed-light.svg" width="100%" alt="Odpowiedź na pytanie: 0,35 ms, 130 ms, 25 ms. Obraz sceny: 29 ms, 757 ms, 64 ms. Milion wierzchołków: 203 ms, 585 ms, 434 ms">
</picture>

Krótsze polecenia to także mniej tokenów do napisania i przeczytania:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/bars-tokens-dark.svg">
  <img src="docs/images/bars-tokens-light.svg" width="100%" alt="Co pisze AI dla czterech modeli: 35,8 kB wobec 50,9 kB. Waga obrazu: 60 kB, 587 kB, 398 kB. Lista narzędzi: 17,8 kB, 19,8 kB, 31 kB">
</picture>

**W czym inni są lepsi.** mcp-for-blender buduje domek o 3 ms, a skrzynię o 12 ms szybciej i krócej odpowiada: nasza odpowiedź podaje wymiary każdej części, od 3 do 7 kB na model zamiast 0,2 kB. Ma też biblioteki gotowych zasobów i generatory modeli AI, których ta wtyczka nie ma.

Dokładny opis pomiaru jest w [angielskiej wersji](README.md#speed).

## Jak to działa

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/flow-dark.svg">
  <img src="docs/images/flow-light.svg" width="100%" alt="Piszesz jedno zdanie, Claude Code albo Codex planuje kroki, program w Ruście je liczy, a Blender buduje model w otwartym oknie">
</picture>

Mały program w Ruście liczy kształty, siatki i obrazy, a cienki dodatek podaje je Blenderowi wprost do pamięci zamiast długim tekstem. Wszystko da się dalej edytować, a jedno cofnięcie cofa jedno polecenie. Lista narzędzi jest w [angielskiej wersji](README.md#how-it-works).

## Bezpieczeństwo

- Działa tylko na Twoim komputerze, z nowym losowym kluczem przy każdym uruchomieniu Blendera.
- Bez zbierania danych i bez konta. Sama wtyczka nigdy nie łączy się z internetem.
- Kroki budowy nie uruchamiają skryptów, nie zmieniają ustawień i nie nadpisują plików.
- Czeka, gdy przeciągasz albo malujesz, i nie cofa Twoich własnych zmian, chyba że o to poprosisz.

## Warto wiedzieć

- Sprawdzone na Windows 11 z Blenderem 5.3.1, Claude Code 2.1.337 i Codeksem 0.169.0. Programy dla Linuksa i macOS budują się automatycznie, ale nikt ich jeszcze ręcznie nie sprawdził.
- Okno Blendera musi być otwarte. Bardzo duże zadania i skrypty Pythona zatrzymują je na chwilę.
- Program dla Windows nie jest podpisany, więc Smart App Control może go zablokować.

## Licencja

[MIT](LICENSE). Blender jest znakiem towarowym Blender Foundation. To niezależny projekt, niezwiązany z Blender Foundation, Anthropic ani OpenAI.
