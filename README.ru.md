<p align="center"><img src="docs/icon.png" width="160" alt="Иконка Galileo for IO"></p>
<h1 align="center">Galileo for IO</h1>
<p align="center">Быстрая программа для настройки мышей и клавиатур IO. Браузер не нужен.</p>
<p align="center"><a href="README.md">English</a> · <b>Русский</b></p>

![Настройка точки срабатывания](docs/travel.png)

Официальный настройщик работает только в браузерах на Chromium. Galileo решает те же повседневные задачи в собственном окне. Написан на Rust и [GPUI](https://www.gpui.rs/).

> Это неофициальный проект. Он не связан с IO и не одобрен компанией.

## Скачать

Возьми `galileo.exe` в [последнем релизе](https://github.com/receiver1/galileo-for-io/releases/latest) (64-битная Windows). Устанавливать ничего не нужно, просто запусти.

Файл не подписан, поэтому Windows может показать предупреждение SmartScreen. Чтобы продолжить, выбери «Подробнее», затем «Выполнить в любом случае».

## Что умеет

**Мышь**
- ступени DPI, частота опроса, высота отрыва, debounce, время до сна, Motion Sync и другие настройки сенсора
- назначение кнопок и макросы
- заряд батареи

**Клавиатура**
- переназначение клавиш, в том числе на слое Fn
- точка срабатывания и rapid trigger у магнитных переключателей
- пары клавиш (SOCD), касание и удержание, переключатель, действия по глубине
- эффекты подсветки, цвет, яркость, скорость и свой цвет у каждой клавиши
- макросы и частота опроса

**Общее**
- профили можно сохранять в файл и загружать
- устройства определяются сами при подключении
- на фон можно поставить свою картинку

Набор разделов зависит от того, что умеет модель.

| Подсветка | Мышь |
|---|---|
| ![Подсветка клавиатуры](docs/light.png) | ![DPI мыши](docs/mouse.png) |

## Какие устройства поддерживаются

| | Модели |
|---|---|
| Мыши | Aurora, Aurora Pro, Ergo Pro, Ergo SE, Nova |
| Type 68 | Magnetic, Magnetic Pro, Pro, SE |
| Type 84 | Type 84, Pro, Magnetic, Magnetic Pro, Magnetic FE, Magnetic Ghost, Magnetic Sakura |
| Type 105 | Magnetic |
| Typex | Typex, Typex Magnetic |

**На живых устройствах проверены только Aurora Pro и Type 68 Magnetic.** Остальные модели на устройстве пока не проверялись. Если у тебя есть такая, напиши в issues, как всё прошло.

Не поддерживаются Airox и Custom 68. Custom 68 настраивается в программе [Vial](https://get.vial.today/).

## Как защищены твои настройки

- Перед первой записью программа сохраняет копию исходных настроек устройства. Вернуть их можно кнопкой «Вернуть и записать».
- После каждой записи она перечитывает устройство и сверяет результат.
- Обновление прошивки и калибровка остаются на [официальном сайте](https://web.io.vision/).

Копии лежат в `%APPDATA%\galileo` на Windows и в `~/.config/galileo` на Linux.

Программой ты пользуешься на свой риск.

## Сборка

Нужен свежий стабильный [Rust](https://rustup.rs/) (собиралось на 1.100). На Windows нужны ещё Visual Studio C++ Build Tools вместе с Windows SDK.

```sh
git clone https://github.com/receiver1/galileo-for-io
cd galileo-for-io
cargo run --release
```

### Linux

Код рассчитан и на Linux (Wayland и X11), но **там его ещё не собирали и не запускали**.

Обычному пользователю Linux не даёт обращаться к этим устройствам. Создай файл `/etc/udev/rules.d/60-galileo.rules`:

```
KERNEL=="hidraw*", ATTRS{idVendor}=="3554", TAG+="uaccess"
KERNEL=="hidraw*", ATTRS{idVendor}=="0c45", TAG+="uaccess"
KERNEL=="hidraw*", ATTRS{idVendor}=="05ac", ATTRS{idProduct}=="0256", TAG+="uaccess"
KERNEL=="hidraw*", ATTRS{idVendor}=="05ac", ATTRS{idProduct}=="024f", TAG+="uaccess"
```

Затем выполни `sudo udevadm control --reload && sudo udevadm trigger` и переподключи устройство.

## Тесты

```sh
cargo test
```

Тестам с пометкой `ignored` нужно подключённое устройство. Часть из них пишет в него и потом возвращает настройки.

## Лицензия и авторство

Код распространяется по [лицензии MIT](LICENSE). На логотип IO и фото устройств она не действует.

Портрет на иконке взят с картины Юстуса Сустерманса «Портрет Галилео Галилея», 1636 год ([общественное достояние](https://commons.wikimedia.org/wiki/File:Justus_Sustermans_-_Portrait_of_Galileo_Galilei,_1636.jpg)). Название IO, логотип и фото устройств принадлежат их владельцам.
