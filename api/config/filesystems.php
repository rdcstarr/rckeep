<?php

return [

    'default' => 'local',

    'disks' => [

        // Nothing is stored or served as a file; the framework still wants a disk to point at.
        'local' => [
            'driver' => 'local',
            'root' => storage_path('app/private'),
            'serve' => false,
            'throw' => true,
            'report' => false,
        ],

    ],

];
